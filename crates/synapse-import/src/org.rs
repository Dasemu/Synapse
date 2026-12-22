//! Parser for `.org` files (Logseq org graphs and plain org notes) into the same outline as
//! the Markdown parser. Headlines become nested blocks; whatever is not understood is kept
//! verbatim.

use crate::config::Config;
use crate::names;
use crate::outline::{Outline, PBlock};
use serde_json::Value;
use std::collections::HashMap;
use synapse_core::Properties;
use synapse_core::parse::property_split;
use synapse_core::position::between;
use uuid::Uuid;

/// `(level, text)` of a headline (`* text`, `** text`, ...).
fn headline(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'*').count();
    if level == 0 {
        return None;
    }
    let rest = &line[level..];
    (rest.is_empty() || rest.starts_with(' ')).then(|| (level, rest.trim()))
}

/// `#+key: value` → `(key, value)`, the key lower-cased.
fn keyword(line: &str) -> Option<(String, &str)> {
    let (key, value) = line.trim_start().strip_prefix("#+")?.split_once(':')?;
    let valid = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    valid.then(|| (key.to_ascii_lowercase(), value.trim()))
}

/// Splits the trailing `:tag1:tag2:` of a headline.
fn split_tags(title: &str) -> (&str, Vec<&str>) {
    let trimmed = title.trim_end();
    let start = trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let last = &trimmed[start..];
    let tag_char = |c: char| c.is_alphanumeric() || "_@#%-:".contains(c);
    if last.len() > 2 && last.starts_with(':') && last.ends_with(':') && last.chars().all(tag_char)
    {
        let tags: Vec<&str> = last.split(':').filter(|t| !t.is_empty()).collect();
        if !tags.is_empty() {
            return (trimmed[..start].trim_end(), tags);
        }
    }
    (title, Vec::new())
}

fn is_planning(line: &str) -> bool {
    let t = line.trim_start();
    ["SCHEDULED:", "DEADLINE:", "CLOSED:"]
        .iter()
        .any(|p| t.starts_with(p))
}

/// Takes the `:PROPERTIES:` drawer that opens `lines` (planning lines may precede it). Keys
/// Synapse cannot store as properties keep the whole drawer as text.
fn take_drawer(lines: &mut Vec<&str>) -> Vec<(String, String)> {
    let Some(start) = lines.iter().position(|l| !is_planning(l)) else {
        return Vec::new();
    };
    if !lines[start].trim().eq_ignore_ascii_case(":PROPERTIES:") {
        return Vec::new();
    }
    let Some(len) = lines[start..]
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case(":END:"))
    else {
        return Vec::new();
    };
    let mut props = Vec::new();
    for line in &lines[start + 1..start + len] {
        if line.trim().is_empty() {
            continue;
        }
        let Some((key, value)) = line
            .trim()
            .strip_prefix(':')
            .and_then(|l| l.split_once(':'))
        else {
            return Vec::new();
        };
        let lower = key.to_ascii_lowercase();
        let key = if lower == "id" || lower == "collapsed" {
            lower
        } else {
            key.to_string()
        };
        if property_split(&format!("{key}:: x")).is_none() {
            return Vec::new();
        }
        props.push((key, value.trim().to_string()));
    }
    lines.drain(start..=start + len);
    props
}

pub fn parse_org(text: &str, cfg: &Config) -> Outline {
    let mut lead: Vec<&str> = Vec::new();
    let mut heads: Vec<(usize, &str, Vec<&str>)> = Vec::new();
    for line in text.lines() {
        if let Some((level, title)) = headline(line) {
            heads.push((level, title, Vec::new()));
        } else if let Some(head) = heads.last_mut() {
            head.2.push(line);
        } else {
            lead.push(line);
        }
    }

    let mut out = Outline::default();
    // File header: property drawer and `#+key:` lines, in any order.
    let mut skip = lead.iter().take_while(|l| l.trim().is_empty()).count();
    lead.drain(..skip);
    for (k, v) in take_drawer(&mut lead) {
        out.page_props.insert(k, Value::String(v));
    }
    skip = 0;
    let mut rest = Vec::new();
    for line in &lead {
        if line.trim().is_empty() {
            skip += 1;
            continue;
        }
        let Some((mut key, value)) = keyword(line) else {
            break;
        };
        if key.starts_with("begin") {
            break;
        }
        skip += 1;
        let mut value = value.to_string();
        if key == "filetags" || key == "tags" {
            key = "tags".into();
            if value.starts_with(':') {
                value = value
                    .split(':')
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
            }
        }
        if out.page_props.contains_key(&key) {
            rest.push(*line);
        } else {
            out.page_props.insert(key, Value::String(value));
        }
    }
    rest.extend_from_slice(&lead[skip..]);

    let mut last_pos: HashMap<Option<usize>, String> = HashMap::new();
    let mut push = |out: &mut Outline,
                    parent: Option<usize>,
                    explicit_id: Option<Uuid>,
                    collapsed: bool,
                    content: String,
                    properties: Properties| {
        let position = between(last_pos.get(&parent).map(String::as_str), None);
        last_pos.insert(parent, position.clone());
        out.blocks.push(PBlock {
            explicit_id,
            parent,
            position,
            content,
            properties,
            collapsed,
        });
    };

    // Text before the first headline: one block per paragraph, `#+begin` blocks kept whole.
    let mut para: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in rest.iter().copied().chain([""]) {
        let lower = line.trim_start().to_ascii_lowercase();
        if lower.starts_with("#+begin_") {
            inside = true;
        } else if lower.starts_with("#+end_") {
            inside = false;
        }
        if line.trim().is_empty() && !inside || line.is_empty() && para.is_empty() {
            if !para.is_empty() {
                let content = convert_body(&para, cfg).join("\n");
                push(&mut out, None, None, false, content, Properties::new());
                para.clear();
            }
        } else {
            para.push(line);
        }
    }
    if !para.is_empty() {
        let content = convert_body(&para, cfg).join("\n");
        push(&mut out, None, None, false, content, Properties::new());
    }

    let mut stack: Vec<(usize, usize)> = Vec::new(); // (level, block index)
    for (level, title, mut body) in heads {
        while stack.last().is_some_and(|&(l, _)| l >= level) {
            stack.pop();
        }
        // Drop the indentation that only aligns the body with its headline.
        let indent = body
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .min()
            .unwrap_or(0)
            .min(level + 1);
        for line in &mut body {
            *line = line.get(indent..).unwrap_or("");
        }
        let mut properties = Properties::new();
        let (mut id, mut collapsed) = (None, false);
        for (k, v) in take_drawer(&mut body) {
            match k.as_str() {
                "id" => match Uuid::parse_str(&v) {
                    Ok(u) => id = Some(u),
                    Err(_) => {
                        properties.insert(k, Value::String(v));
                    }
                },
                "collapsed" => collapsed = v == "true" || v == "t",
                _ => {
                    properties.insert(k, Value::String(v));
                }
            }
        }
        while body.last().is_some_and(|l| l.trim().is_empty()) {
            body.pop();
        }
        let (title, tags) = split_tags(title);
        let mut first = inline(title, cfg);
        for tag in tags {
            if !first.is_empty() {
                first.push(' ');
            }
            first.push('#');
            first.push_str(tag);
        }
        let mut lines = convert_body(&body, cfg);
        if !first.is_empty() {
            lines.insert(0, first);
        }
        let parent = stack.last().map(|&(_, i)| i);
        stack.push((level, out.blocks.len()));
        push(
            &mut out,
            parent,
            id,
            collapsed,
            lines.join("\n"),
            properties,
        );
    }
    out
}

/// Index of the `#+end_<name>` closing the block opened just before `from`.
fn block_end(lines: &[&str], from: usize, name: &str) -> Option<usize> {
    let end = format!("#+end_{name}");
    lines[from..]
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case(&end))
        .map(|i| i + from)
}

fn convert_body(lines: &[&str], cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(begin) = lower.strip_prefix("#+begin_") {
            let name = begin.split_whitespace().next().unwrap_or("");
            let Some(end) = block_end(lines, i, name) else {
                out.push(line.to_string());
                continue;
            };
            let inner = &lines[i..end];
            let fenced = inner.iter().any(|l| l.trim_start().starts_with("```"));
            match name {
                "src" | "example" if !fenced => {
                    let lang = if name == "src" {
                        trimmed.split_whitespace().nth(1).unwrap_or("")
                    } else {
                        ""
                    };
                    out.push(format!("```{lang}"));
                    out.extend(inner.iter().map(|l| unescape(l)));
                    out.push("```".into());
                }
                "quote" => {
                    out.extend(
                        inner
                            .iter()
                            .map(|l| format!("> {}", inline(l, cfg)).trim_end().to_string()),
                    );
                }
                _ => out.extend(lines[i - 1..=end].iter().map(|l| l.to_string())),
            }
            i = end + 1;
        } else if trimmed.starts_with("|-") && trimmed.ends_with('|') {
            out.push(line.replace('+', "|"));
        } else {
            out.push(inline(line, cfg));
        }
    }
    out
}

/// Removes org's comma escape inside blocks (`,* x`, `,#+x`).
fn unescape(line: &str) -> String {
    let t = line.trim_start();
    if t.starts_with(",*") || t.starts_with(",#+") {
        let indent = line.len() - t.len();
        format!("{}{}", &line[..indent], &t[1..])
    } else {
        line.to_string()
    }
}

/// End (exclusive) of an emphasis span opening at `i`, following org's border rules.
fn closing(s: &str, i: usize, marker: u8) -> Option<usize> {
    let b = s.as_bytes();
    let before_ok = s[..i]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "-({'\"".contains(c));
    let next = s[i + 1..].chars().next()?;
    if !before_ok || next.is_whitespace() || next == marker as char {
        return None;
    }
    let mut j = i + 1 + next.len_utf8();
    while j < b.len() {
        if b[j] == marker {
            let inner_ok = s[..j]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace());
            let after_ok = s[j + 1..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || "-.,;:!?'\")}[\\".contains(c));
            if inner_ok && after_ok {
                // A path (`/usr/local/`) is not italic text.
                return (marker != b'/' || !s[i + 1..j].contains('/')).then_some(j + 1);
            }
        }
        j += 1;
    }
    None
}

/// Org inline markup (links, emphasis, verbatim) as Synapse Markdown.
fn inline(s: &str, cfg: &Config) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with("[[")
            && let Some((text, len)) = link(rest, cfg)
        {
            out.push_str(&text);
            i += len;
            continue;
        }
        // Macros, block refs and bare URLs are copied untouched.
        let verbatim = if rest.starts_with("{{") {
            rest.find("}}").map(|j| j + 2)
        } else if rest.starts_with("((") {
            rest.find("))").map(|j| j + 2)
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            Some(rest.find(char::is_whitespace).unwrap_or(rest.len()))
        } else {
            None
        };
        if let Some(len) = verbatim {
            out.push_str(&rest[..len]);
            i += len;
            continue;
        }
        let marker = rest.as_bytes()[0];
        if matches!(marker, b'*' | b'/' | b'+' | b'=' | b'~')
            && let Some(end) = closing(s, i, marker)
        {
            let inner = &s[i + 1..end - 1];
            match marker {
                b'=' | b'~' if !inner.contains('`') => {
                    out.push('`');
                    out.push_str(inner);
                    out.push('`');
                }
                b'=' | b'~' => out.push_str(&s[i..end]),
                _ => {
                    let wrap = match marker {
                        b'*' => "**",
                        b'/' => "*",
                        _ => "~~",
                    };
                    out.push_str(wrap);
                    out.push_str(&inline(inner, cfg));
                    out.push_str(wrap);
                }
            }
            i = end;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// `[[target]]` or `[[target][description]]` at the start of `s`: replacement and length.
fn link(s: &str, cfg: &Config) -> Option<(String, usize)> {
    let body = &s[2..];
    let split = body.find("][");
    let close = body.find("]]")?;
    let (target, desc, len) = match split {
        Some(at) if at < close => {
            let end = at + 2 + body[at + 2..].find("]]")?;
            (&body[..at], Some(&body[at + 2..end]), end + 4)
        }
        _ => {
            // `[[a [[b]] c]]` is a page name with a nested link: leave it alone.
            if body[..close].contains("[[") {
                return None;
            }
            (&body[..close], None, close + 4)
        }
    };
    Some((convert_link(target, desc, cfg)?, len))
}

const IMAGES: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"];

/// Makes a path usable as a Markdown link target (no spaces or parentheses).
fn encode(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
}

/// `None` keeps the org link as it is (internal and unknown targets).
fn convert_link(target: &str, desc: Option<&str>, cfg: &Config) -> Option<String> {
    let desc = desc.filter(|d| !d.is_empty()).map(|d| inline(d, cfg));
    let with = |link: String| match &desc {
        Some(d) => format!("{d} {link}"),
        None => link,
    };
    if target.starts_with('*') || target.starts_with('#') || target.is_empty() {
        return None;
    }
    if let Some(id) = target.strip_prefix("id:") {
        let id = Uuid::parse_str(id).ok()?;
        return Some(with(format!("(({id}))")));
    }
    if target.starts_with("((") {
        return Some(with(target.to_string()));
    }
    if target.contains("://") || target.starts_with("mailto:") {
        let url = target
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29");
        return Some(match &desc {
            Some(d) => format!("[{d}]({url})"),
            None => url,
        });
    }
    let file = target.strip_prefix("file:");
    let path = file.unwrap_or(target);
    let name = path.rsplit('/').next().unwrap_or(path);
    let is_path = file.is_some()
        || path.starts_with("./")
        || path.starts_with("../")
        || path.starts_with('/');
    let asset = path.starts_with("../assets/") || path.starts_with("assets/");
    if is_path || asset {
        let lower = name.to_ascii_lowercase();
        if !asset
            && let Some((stem, ext)) = name.rsplit_once('.')
            && (ext == "org" || ext == "md")
        {
            let title = names::journal_date(stem, cfg)
                .map(synapse_core::journal_title)
                .unwrap_or_else(|| names::title_from_stem(stem, cfg));
            return Some(with(format!("[[{title}]]")));
        }
        let path = match path.strip_prefix("assets/") {
            Some(p) => format!("../assets/{p}"),
            None => path.to_string(),
        };
        let mut url = encode(&path);
        if !asset && file.is_some() {
            url = format!("file:{url}");
        }
        let label = desc.clone().unwrap_or_else(|| name.to_string());
        let bang = if IMAGES.iter().any(|e| lower.ends_with(e)) {
            "!"
        } else {
            ""
        };
        return Some(format!("{bang}[{label}]({url})"));
    }
    Some(match desc {
        Some(d) if d != target => format!("{d} ([[{target}]])"),
        _ => format!("[[{target}]]"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(s: &str) -> String {
        inline(s, &Config::default())
    }

    fn parse(s: &str) -> Outline {
        parse_org(s, &Config::default())
    }

    #[test]
    fn inline_markup() {
        assert_eq!(
            conv("*bold* /it/ =code= ~a*b~ +gone+"),
            "**bold** *it* `code` `a*b` ~~gone~~"
        );
        assert_eq!(conv("*/both/*, (=x=)."), "***both***, (`x`).");
        for same in [
            "2 * 3 * 4",
            "a + b + c",
            "/usr/local/ and/or http://a.com/b/ x=1 y=2",
            "snake_case _under_ {{query (task TODO)}}",
            "[[*Heading][h]] [[#custom]] [[a [[b]] c]] [#A] [ ] x",
            "unclosed *bold and [[link",
        ] {
            assert_eq!(conv(same), same);
        }
    }

    #[test]
    fn links() {
        assert_eq!(conv("[[Page]] #[[two words]]"), "[[Page]] #[[two words]]");
        assert_eq!(conv("[[Page][see /this/]]"), "see *this* ([[Page]])");
        assert_eq!(
            conv("[[https://a.com/x y][A]] [[https://b.com]]"),
            "[A](https://a.com/x%20y) https://b.com"
        );
        assert_eq!(
            conv("[[file:../assets/my pic.png][pic]] [[../assets/d.pdf]]"),
            "![pic](../assets/my%20pic.png) [d.pdf](../assets/d.pdf)"
        );
        assert_eq!(
            conv("[[file:other___page.org][o]] [[file:/tmp/a.txt][t]]"),
            "o [[other___page]] [t](file:/tmp/a.txt)"
        );
        assert_eq!(
            conv("[[id:11111111-1111-4111-8111-111111111111][there]]"),
            "there ((11111111-1111-4111-8111-111111111111))"
        );
        assert_eq!(conv("[[id:nope][x]]"), "[[id:nope][x]]");
    }

    #[test]
    fn headlines_and_header() {
        let o = parse(
            "#+title: My Page\n#+alias: mp, other\n#+filetags: :a:b:\n\nintro\n\nmore intro\n\
             * TODO [#A] write :work:urgent:\n  SCHEDULED: <2024-01-02 Tue>\n  :PROPERTIES:\n  \
             :id: 11111111-1111-4111-8111-111111111111\n  :owner: me\n  :collapsed: true\n  \
             :END:\n  body\n** DONE child\nDEADLINE: <2024-02-01 Thu>\n*** grandchild\n* second\n",
        );
        assert_eq!(o.page_props["title"], "My Page");
        assert_eq!(o.page_props["alias"], "mp, other");
        assert_eq!(o.page_props["tags"], "a, b");
        let b = &o.blocks;
        let texts: Vec<_> = b.iter().map(|b| b.content.as_str()).collect();
        assert_eq!(
            texts,
            [
                "intro",
                "more intro",
                "TODO [#A] write #work #urgent\nSCHEDULED: <2024-01-02 Tue>\nbody",
                "DONE child\nDEADLINE: <2024-02-01 Thu>",
                "grandchild",
                "second",
            ]
        );
        assert!(b[2].explicit_id.is_some() && b[2].collapsed);
        assert_eq!(b[2].properties["owner"], "me");
        assert_eq!(b[3].parent, Some(2));
        assert_eq!(b[4].parent, Some(3));
        assert_eq!(b[5].parent, None);
        assert!(b[2].position < b[5].position);
    }

    #[test]
    fn blocks_tables_and_unknown_text() {
        let o = parse(
            "* code\n#+BEGIN_SRC rust\nlet a = *b*;\n,* not a headline\n#+END_SRC\n\
             #+begin_quote\nsaid /so/\n#+end_quote\n#+BEGIN_EXAMPLE\n=raw=\n#+END_EXAMPLE\n\
             | a | *b* |\n|---+---|\n- [ ] item\n  1. sub\n#+BEGIN_CENTER\n*x*\n#+END_CENTER\n\
             :LOGBOOK:\nCLOCK: [2024-01-01 Mon 10:00]\n:END:\n#+BEGIN_SRC\nopen ended",
        );
        assert_eq!(
            o.blocks[0].content,
            "code\n```rust\nlet a = *b*;\n* not a headline\n```\n> said *so*\n```\n=raw=\n```\n\
             | a | **b** |\n|---|---|\n- [ ] item\n  1. sub\n#+BEGIN_CENTER\n*x*\n#+END_CENTER\n\
             :LOGBOOK:\nCLOCK: [2024-01-01 Mon 10:00]\n:END:\n#+BEGIN_SRC\nopen ended"
        );
    }

    #[test]
    fn drawer_with_odd_keys_stays_text() {
        let o = parse("* a\n:PROPERTIES:\n:header-args+: x\n:END:\n");
        assert_eq!(
            o.blocks[0].content,
            "a\n:PROPERTIES:\n:header-args+: x\n:END:"
        );
        assert!(o.blocks[0].properties.is_empty());
        for s in ["", "*", "** \n* ", "#+title:\n", ":PROPERTIES:\n"] {
            parse(s);
        }
    }
}
