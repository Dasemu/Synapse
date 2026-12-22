//! Queries written inside notes (`{{query <expression>}}`), in the style of Logseq's simple
//! queries. An expression is parsed into an [`Expr`] tree and compiled to one parameterised
//! SQL statement over `blocks` and `pages`; the syntax is documented in `docs/queries.md`.

use crate::error::{Error, Result};
use crate::model::{Block, BlockId, title_key};
use crate::parse::property_split;
use crate::store::{BLOCK_COLS, Graph, block_row, parse_day};
use chrono::{Days, Months, NaiveDate};
use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value;

/// Results returned when a query has no `(limit n)`.
pub const DEFAULT_LIMIT: u32 = 100;
/// Highest accepted `(limit n)`.
pub const MAX_LIMIT: u32 = 500;
const MAX_DEPTH: usize = 32;
const MARKERS: [&str; 7] = [
    "TODO",
    "DOING",
    "NOW",
    "LATER",
    "DONE",
    "CANCELED",
    "CANCELLED",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Page(String),
    Tag(String),
    Task(Vec<String>),
    Priority(Vec<String>),
    Between(NaiveDate, NaiveDate),
    Property(String, Option<String>),
    Type(String),
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Created,
    Updated,
    Title,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub expr: Expr,
    pub sort: SortKey,
    pub descending: bool,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueryHit {
    pub block: Block,
    pub page_title: String,
    pub journal_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryResult {
    pub hits: Vec<QueryHit>,
    /// More blocks matched than the limit allowed.
    pub truncated: bool,
}

#[derive(Debug, PartialEq)]
enum Token {
    Open,
    Close,
    Page(String),
    Tag(String),
    Quoted(String),
    Word(String),
}

fn bad(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

fn tokenize(src: &str) -> Result<Vec<Token>> {
    let mut out = Vec::new();
    let mut rest = src.trim_start();
    while !rest.is_empty() {
        let (token, len) = if rest.starts_with('(') {
            (Token::Open, 1)
        } else if rest.starts_with(')') {
            (Token::Close, 1)
        } else if let Some(s) = rest.strip_prefix("[[") {
            let end = s.find("]]").ok_or_else(|| bad("missing ]]"))?;
            (Token::Page(s[..end].trim().to_string()), end + 4)
        } else if let Some(s) = rest.strip_prefix("#[[") {
            let end = s.find("]]").ok_or_else(|| bad("missing ]]"))?;
            (Token::Tag(s[..end].trim().to_string()), end + 5)
        } else if let Some(s) = rest.strip_prefix('"') {
            let end = s.find('"').ok_or_else(|| bad("missing closing quote"))?;
            (Token::Quoted(s[..end].to_string()), end + 2)
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '"')
                .unwrap_or(rest.len());
            let word = &rest[..end];
            let token = match word.strip_prefix('#') {
                Some(tag) if !tag.is_empty() => Token::Tag(tag.to_string()),
                _ => Token::Word(word.to_string()),
            };
            (token, end)
        };
        out.push(token);
        rest = rest[len..].trim_start();
    }
    Ok(out)
}

/// `2026-01-31`, `today`, `yesterday`, `tomorrow` or an offset from today: `-7d`, `+2w`,
/// `-1m`, `1y`.
fn date(word: &str, today: NaiveDate) -> Result<NaiveDate> {
    let w = word.to_lowercase();
    let named = match w.as_str() {
        "today" => Some(today),
        "yesterday" => today.pred_opt(),
        "tomorrow" => today.succ_opt(),
        _ => parse_day(&w),
    };
    if let Some(d) = named {
        return Ok(d);
    }
    let invalid = || bad(format!("invalid date \"{word}\""));
    let unit = w.chars().last().ok_or_else(invalid)?;
    let n: i32 = w[..w.len() - unit.len_utf8()]
        .parse()
        .map_err(|_| invalid())?;
    let size = n.unsigned_abs();
    let months = |m: u32| {
        if n < 0 {
            today.checked_sub_months(Months::new(m))
        } else {
            today.checked_add_months(Months::new(m))
        }
    };
    let days = |d: u64| {
        if n < 0 {
            today.checked_sub_days(Days::new(d))
        } else {
            today.checked_add_days(Days::new(d))
        }
    };
    match unit {
        'd' => days(u64::from(size)),
        'w' => days(u64::from(size) * 7),
        'm' => months(size),
        'y' => size.checked_mul(12).and_then(months),
        _ => None,
    }
    .ok_or_else(invalid)
}

struct Parser {
    tokens: std::vec::IntoIter<Token>,
    today: NaiveDate,
    sort: Option<(SortKey, bool)>,
    limit: Option<u32>,
}

impl Parser {
    fn next(&mut self) -> Result<Token> {
        self.tokens.next().ok_or_else(|| bad("missing )"))
    }

    /// The plain arguments of an operator, up to its `)`.
    fn args(&mut self, op: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        loop {
            match self.next()? {
                Token::Close => return Ok(out),
                Token::Word(w) | Token::Quoted(w) | Token::Tag(w) => out.push(w),
                Token::Page(p) => out.push(p),
                Token::Open => return Err(bad(format!("({op} ...) takes no nested expression"))),
            }
        }
    }

    /// One term. `None` for `sort-by` and `limit`, which only set options; they are allowed
    /// where `options` says so (top level and inside a top-level `and`).
    fn term(&mut self, token: Token, depth: usize, options: bool) -> Result<Option<Expr>> {
        if depth > MAX_DEPTH {
            return Err(bad("query is nested too deeply"));
        }
        Ok(Some(match token {
            Token::Page(p) if !p.is_empty() => Expr::Page(p),
            Token::Tag(t) if !t.is_empty() => Expr::Tag(t),
            Token::Quoted(t) if !t.is_empty() => Expr::Text(t),
            Token::Page(_) | Token::Tag(_) | Token::Quoted(_) => return Err(bad("empty term")),
            Token::Close => return Err(bad("unexpected )")),
            Token::Word(w) => {
                return Err(bad(format!(
                    "unexpected \"{w}\": quote it to search for text"
                )));
            }
            Token::Open => return self.operator(depth, options),
        }))
    }

    fn operator(&mut self, depth: usize, options: bool) -> Result<Option<Expr>> {
        let Token::Word(op) = self.next()? else {
            return Err(bad("expected an operator after ("));
        };
        let op = op.to_lowercase();
        Ok(Some(match op.as_str() {
            "and" | "or" | "not" => {
                let mut terms = Vec::new();
                loop {
                    let t = self.next()?;
                    if t == Token::Close {
                        break;
                    }
                    let inside = options && depth == 0 && op == "and";
                    if let Some(e) = self.term(t, depth + 1, inside)? {
                        terms.push(e);
                    }
                }
                if terms.is_empty() {
                    return Err(bad(format!("({op}) needs at least one term")));
                }
                match op.as_str() {
                    "and" => Expr::And(terms),
                    "or" => Expr::Or(terms),
                    // `(not a b)`: neither a nor b.
                    _ => Expr::Not(Box::new(Expr::Or(terms))),
                }
            }
            "task" => {
                let markers: Vec<String> =
                    self.args(&op)?.iter().map(|a| a.to_uppercase()).collect();
                if let Some(m) = markers.iter().find(|m| !MARKERS.contains(&m.as_str())) {
                    return Err(bad(format!("unknown task state \"{m}\"")));
                }
                if markers.is_empty() {
                    return Err(bad("(task ...) needs a state such as TODO"));
                }
                Expr::Task(markers)
            }
            "priority" => {
                let p: Vec<String> = self.args(&op)?.iter().map(|a| a.to_uppercase()).collect();
                if p.is_empty() || p.iter().any(|a| !["A", "B", "C"].contains(&a.as_str())) {
                    return Err(bad("(priority ...) takes A, B or C"));
                }
                Expr::Priority(p)
            }
            "between" => {
                let a = self.args(&op)?;
                let [from, to] = a.as_slice() else {
                    return Err(bad("(between ...) takes two dates"));
                };
                let (from, to) = (date(from, self.today)?, date(to, self.today)?);
                Expr::Between(from.min(to), from.max(to))
            }
            "property" => {
                let a = self.args(&op)?;
                match a.as_slice() {
                    [k] => Expr::Property(k.clone(), None),
                    [k, v] => Expr::Property(k.clone(), Some(v.clone())),
                    _ => return Err(bad("(property ...) takes a key and an optional value")),
                }
            }
            "type" => {
                let a = self.args(&op)?;
                if a.is_empty() {
                    return Err(bad("(type ...) needs a name"));
                }
                Expr::Type(a.join(" "))
            }
            "sort-by" | "limit" if !options => {
                return Err(bad(format!(
                    "({op} ...) only goes at the top level of a query"
                )));
            }
            "sort-by" => {
                let a = self.args(&op)?;
                let key = match a.first().map(|k| k.to_lowercase()).as_deref() {
                    Some("created") => SortKey::Created,
                    Some("updated") => SortKey::Updated,
                    Some("title") => SortKey::Title,
                    _ => return Err(bad("(sort-by ...) takes created, updated or title")),
                };
                let desc = match a.get(1).map(|d| d.to_lowercase()).as_deref() {
                    None => key != SortKey::Title,
                    Some("desc") => true,
                    Some("asc") => false,
                    _ => return Err(bad("sort direction is asc or desc")),
                };
                if a.len() > 2 {
                    return Err(bad("(sort-by ...) takes a field and a direction"));
                }
                self.sort = Some((key, desc));
                return Ok(None);
            }
            "limit" => {
                let n = match self.args(&op)?.as_slice() {
                    [n] => n.parse::<u32>().ok().filter(|n| *n > 0),
                    _ => None,
                };
                self.limit = Some(
                    n.ok_or_else(|| bad("(limit ...) takes a positive number"))?
                        .min(MAX_LIMIT),
                );
                return Ok(None);
            }
            _ => return Err(bad(format!("unknown operator \"{op}\""))),
        }))
    }
}

/// Parses a query expression. Several top-level terms are combined with `and`.
pub fn parse_query(src: &str, today: NaiveDate) -> Result<Query> {
    let mut p = Parser {
        tokens: tokenize(src)?.into_iter(),
        today,
        sort: None,
        limit: None,
    };
    let mut terms = Vec::new();
    while let Some(t) = p.tokens.next() {
        if let Some(e) = p.term(t, 0, true)? {
            terms.push(e);
        }
    }
    let expr = match terms.len() {
        0 => return Err(bad("empty query")),
        1 => terms.remove(0),
        _ => Expr::And(terms),
    };
    let (sort, descending) = p.sort.unwrap_or((SortKey::Updated, true));
    Ok(Query {
        expr,
        sort,
        descending,
        limit: p.limit.unwrap_or(DEFAULT_LIMIT),
    })
}

/// The task marker a block starts with.
fn marker(content: &str) -> Option<&'static str> {
    let word = content.split([' ', '\n']).next()?;
    MARKERS.into_iter().find(|m| *m == word)
}

/// `[#A]` right after the optional task marker.
fn priority(content: &str) -> Option<&str> {
    let rest = match marker(content) {
        Some(m) => content[m.len()..].trim_start(),
        None => content,
    };
    let p = rest.strip_prefix("[#")?;
    (p.get(1..2) == Some("]")).then(|| &p[..1])
}

fn plain(value: &str) -> String {
    let v = value.trim().trim_start_matches('#');
    let v = v
        .strip_prefix("[[")
        .and_then(|v| v.strip_suffix("]]"))
        .unwrap_or(v);
    v.trim().to_lowercase()
}

/// Whether a property value (text, number or list, as stored) is or lists `wanted`.
fn value_matches(value: &str, wanted: &str) -> bool {
    plain(value) == wanted || value.split(',').any(|v| plain(v) == wanted)
}

/// Looks at the block's stored properties and at `key:: value` lines in its text.
fn has_property(content: &str, properties: &str, key: &str, wanted: Option<&str>) -> bool {
    let matches = |v: &str| wanted.is_none_or(|w| value_matches(v, w));
    let stored: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(properties).unwrap_or_default();
    let in_map = stored.iter().any(|(k, v)| {
        k.to_lowercase() == key
            && match v {
                serde_json::Value::String(s) => matches(s),
                serde_json::Value::Array(a) => {
                    wanted.is_none()
                        || a.iter()
                            .any(|x| matches(x.as_str().unwrap_or(&x.to_string())))
                }
                other => matches(&other.to_string()),
            }
    });
    in_map
        || content
            .lines()
            .filter_map(property_split)
            .any(|(k, v)| k.to_lowercase() == key && matches(v))
}

fn register(g: &Graph) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    let conn = g.conn();
    // SQLite's `lower` only folds ASCII.
    conn.create_scalar_function("syn_lower", 1, flags, |c| {
        Ok(c.get::<Option<String>>(0)?
            .unwrap_or_default()
            .to_lowercase())
    })?;
    conn.create_scalar_function("syn_marker", 1, flags, |c| {
        Ok(marker(&c.get::<String>(0)?).unwrap_or_default())
    })?;
    conn.create_scalar_function("syn_priority", 1, flags, |c| {
        Ok(priority(&c.get::<String>(0)?)
            .unwrap_or_default()
            .to_uppercase())
    })?;
    conn.create_scalar_function("syn_property", 4, flags, |c| {
        Ok(has_property(
            &c.get::<String>(0)?,
            &c.get::<String>(1)?,
            &c.get::<String>(2)?,
            c.get::<Option<String>>(3)?.as_deref(),
        ))
    })?;
    Ok(())
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// A condition matching blocks that reference `name` (or an alias of its page).
fn refers_to(g: &Graph, name: &str, params: &mut Vec<Value>) -> Result<String> {
    let mut keys = vec![title_key(name)];
    if let Some(p) = g.page_by_title(name)? {
        keys.push(title_key(&p.title));
        keys.extend(g.aliases_of(p.id)?.iter().map(|a| title_key(a)));
    }
    keys.sort();
    keys.dedup();
    let sql = format!(
        "EXISTS (SELECT 1 FROM refs r WHERE r.block_id=b.id AND r.target_key IN ({}))",
        placeholders(keys.len())
    );
    params.extend(keys.into_iter().map(Value::Text));
    Ok(sql)
}

fn compile(g: &Graph, expr: &Expr, params: &mut Vec<Value>) -> Result<String> {
    let text = |s: &str| Value::Text(s.to_string());
    Ok(match expr {
        Expr::And(v) | Expr::Or(v) => {
            let parts = v
                .iter()
                .map(|e| compile(g, e, params))
                .collect::<Result<Vec<_>>>()?;
            let op = if matches!(expr, Expr::And(_)) {
                " AND "
            } else {
                " OR "
            };
            format!("({})", parts.join(op))
        }
        Expr::Not(e) => format!("NOT {}", compile(g, e, params)?),
        Expr::Page(name) => refers_to(g, name, params)?,
        Expr::Tag(name) => {
            let mentioned = refers_to(g, name, params)?;
            params.push(Value::Text(title_key(name)));
            format!("({mentioned} OR p.id IN (SELECT page_id FROM page_tags WHERE tag_key=?))")
        }
        Expr::Task(markers) => {
            params.extend(markers.iter().map(|m| text(m)));
            format!("syn_marker(b.content) IN ({})", placeholders(markers.len()))
        }
        Expr::Priority(p) => {
            params.extend(p.iter().map(|m| text(m)));
            format!("syn_priority(b.content) IN ({})", placeholders(p.len()))
        }
        Expr::Between(from, to) => {
            params.push(Value::Text(from.to_string()));
            params.push(Value::Text(to.to_string()));
            "coalesce(p.journal_date, date(b.created_at / 1000, 'unixepoch', 'localtime'))
             BETWEEN ? AND ?"
                .into()
        }
        Expr::Property(key, value) => {
            params.push(Value::Text(key.to_lowercase()));
            params.push(match value {
                Some(v) => Value::Text(plain(v)),
                None => Value::Null,
            });
            "syn_property(b.content, b.properties, ?, ?)".into()
        }
        Expr::Type(name) => {
            params.push(Value::Text(title_key(name)));
            "syn_lower(json_extract(p.types, '$[0]')) = ?".into()
        }
        Expr::Text(t) => {
            params.push(Value::Text(t.to_lowercase()));
            "instr(syn_lower(b.content), ?) > 0".into()
        }
    })
}

impl Graph {
    /// Runs the query written in `source`. `host` is the block holding it, which never
    /// matches; neither do other query blocks or blocks of templates. Errors in the
    /// expression are [`Error::Invalid`] with a message meant for the user.
    pub fn run_query(&self, source: &str, host: Option<BlockId>) -> Result<QueryResult> {
        let query = parse_query(source, self.today())?;
        register(self)?;
        let mut params = Vec::new();
        let filter = compile(self, &query.expr, &mut params)?;
        params.push(Value::Text(
            host.map(|id| id.to_string()).unwrap_or_default(),
        ));
        params.push(Value::Integer(i64::from(query.limit) + 1));
        let columns = BLOCK_COLS
            .split(", ")
            .map(|c| format!("b.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let dir = if query.descending { "DESC" } else { "ASC" };
        let order = match query.sort {
            SortKey::Created => format!("b.created_at {dir}, p.id, b.position"),
            SortKey::Updated => format!("b.updated_at {dir}, p.id, b.position"),
            SortKey::Title => format!("syn_lower(p.title) {dir}, p.id, b.position"),
        };
        let sql = format!(
            "SELECT {columns}, p.title, p.journal_date FROM blocks b JOIN pages p ON p.id = b.page_id
             WHERE {filter} AND b.id != ? AND p.kind != 'template'
               AND instr(b.content, '{{{{query ') = 0
             ORDER BY {order}, b.id LIMIT ?"
        );
        let mut st = self.conn().prepare(&sql)?;
        let mut hits = st
            .query_map(rusqlite::params_from_iter(params), |r| {
                Ok(QueryHit {
                    block: block_row(r)?,
                    page_title: r.get(9)?,
                    journal_date: r.get::<_, Option<String>>(10)?.and_then(|s| parse_day(&s)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let truncated = hits.len() > query.limit as usize;
        hits.truncate(query.limit as usize);
        Ok(QueryResult { hits, truncated })
    }
}
