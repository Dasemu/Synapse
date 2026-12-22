//! Logseq queries. Simple `{{query ...}}` queries are Synapse's own query syntax and stay as
//! they are (journal date links in `between` become ISO dates); advanced Datalog queries are
//! kept as code blocks and reported.

/// Filters of simple queries that Synapse understands.
const FILTERS: [&str; 10] = [
    "and", "or", "not", "task", "priority", "between", "property", "type", "sort-by", "limit",
];

#[derive(Debug, Default, PartialEq)]
pub struct Queries {
    /// First line of each advanced query left as a code block.
    pub unconverted: Vec<String>,
    /// Simple-query filters Synapse may not evaluate.
    pub unknown_filters: Vec<String>,
}

/// Rewrites the queries of one block; text inside code fences is left alone.
pub fn convert(content: &str, found: &mut Queries) -> String {
    if !content.contains("{{query") && !content.to_ascii_lowercase().contains("#+begin_query") {
        return content.to_string();
    }
    let lines: Vec<&str> = content.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut fence = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        if !fence && line.trim().eq_ignore_ascii_case("#+begin_query") {
            let end = lines[i..]
                .iter()
                .position(|l| l.trim().eq_ignore_ascii_case("#+end_query"));
            if let Some(end) = end {
                let title = lines[i..i + end]
                    .iter()
                    .find(|l| !l.trim().is_empty())
                    .map_or("", |l| l.trim());
                found.unconverted.push(title.to_string());
                out.push("```clojure".into());
                out.extend(lines[i - 1..=i + end].iter().map(|l| l.to_string()));
                out.push("```".into());
                i += end + 1;
                continue;
            }
        }
        if fence {
            out.push(line.to_string());
        } else {
            out.push(convert_line(line, found));
        }
    }
    out.join("\n")
}

/// Length of the `{{query ...}}` macro at the start of `s`.
fn macro_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let (mut depth, mut string, mut i) = (0i32, false, 2);
    while i < b.len() {
        match b[i] {
            b'\\' if string => i += 1,
            b'"' => string = !string,
            b'(' | b'[' | b'{' if !string => depth += 1,
            b'}' if !string && depth <= 0 && b.get(i + 1) == Some(&b'}') => return Some(i + 2),
            b')' | b']' | b'}' if !string => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

fn convert_line(line: &str, found: &mut Queries) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("{{query ") {
        let tail = &rest[at..];
        // Inside inline code it is only text.
        let code = (out.matches('`').count() + rest[..at].matches('`').count()) % 2 == 1;
        let Some(len) = macro_len(tail).filter(|_| !code) else {
            out.push_str(&rest[..at + 2]);
            rest = &rest[at + 2..];
            continue;
        };
        let query = &tail[..len];
        let expr = query["{{query ".len()..len - 2].trim();
        out.push_str(&rest[..at]);
        if expr.starts_with("[:") || expr.starts_with('{') {
            found.unconverted.push(query.to_string());
            if !out.trim().is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("```clojure\n{query}\n```"));
            if !tail[len..].trim().is_empty() {
                out.push('\n');
            }
        } else {
            note_filters(expr, found);
            out.push_str(&iso_between(query));
        }
        rest = &tail[len..];
    }
    out.push_str(rest);
    out
}

fn note_filters(expr: &str, found: &mut Queries) {
    let mut string = false;
    for (i, c) in expr.char_indices() {
        if c == '"' {
            string = !string;
        } else if c == '(' && !string {
            let mut words = expr[i + 1..]
                .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                .filter(|w| !w.is_empty());
            let mut name = words.next().unwrap_or("").to_string();
            let mut known = FILTERS.contains(&name.as_str());
            // Synapse sorts by fewer fields than Logseq.
            if name == "sort-by"
                && let Some(field) = words.next()
                && !["created", "updated", "title"].contains(&field)
            {
                name = format!("sort-by {field}");
                known = false;
            }
            if !name.is_empty() && !known && !found.unknown_filters.contains(&name) {
                found.unknown_filters.push(name);
            }
        }
    }
}

/// `(between [[2024-01-01]] [[2024-01-31]])` → `(between 2024-01-01 2024-01-31)`.
fn iso_between(query: &str) -> String {
    let mut out = String::new();
    let mut rest = query;
    while let Some(at) = rest.find("(between ") {
        let tail = &rest[at..];
        let end = tail.find(')').unwrap_or(tail.len());
        let mut clause = tail[..end].to_string();
        for word in tail[..end].split("[[").skip(1) {
            if let Some((inner, _)) = word.split_once("]]")
                && chrono::NaiveDate::parse_from_str(inner, "%Y-%m-%d").is_ok()
            {
                clause = clause.replace(&format!("[[{inner}]]"), inner);
            }
        }
        out.push_str(&rest[..at]);
        out.push_str(&clause);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str) -> (String, Queries) {
        let mut q = Queries::default();
        (convert(s, &mut q), q)
    }

    #[test]
    fn simple_queries_stay() {
        let (out, q) =
            run("{{query (and [[A]] (task TODO DOING) (between [[2024-01-01]] [[2024-01-31]]))}}");
        assert_eq!(
            out,
            "{{query (and [[A]] (task TODO DOING) (between 2024-01-01 2024-01-31))}}"
        );
        assert_eq!(q, Queries::default());
        let src = "{{query (and (priority A) (page-tags x) (sort-by created-at))}}";
        let (out, q) = run(src);
        assert_eq!(out, src);
        assert_eq!(q.unknown_filters, ["page-tags", "sort-by created-at"]);
        let same = "`{{query [:find x]}}` and {{query unclosed";
        assert_eq!(run(same).0, same);
        let same = "```\n{{query [:find x]}}\n```";
        assert_eq!(run(same).0, same);
    }

    #[test]
    fn advanced_queries_become_code() {
        let (out, q) = run("see {{query [:find (pull ?b [*]) :where {}]}} now");
        assert_eq!(
            out,
            "see \n```clojure\n{{query [:find (pull ?b [*]) :where {}]}}\n```\n now"
        );
        assert_eq!(q.unconverted.len(), 1);
        let src = "#+BEGIN_QUERY\n{:title \"x\"\n :query [:find ?b]}\n#+END_QUERY";
        let (out, q) = run(src);
        assert_eq!(out, format!("```clojure\n{src}\n```"));
        assert_eq!(q.unconverted, ["{:title \"x\""]);
        assert_eq!(run(&out).0, out);
    }
}
