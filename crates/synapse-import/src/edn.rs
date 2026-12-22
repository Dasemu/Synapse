//! A small EDN reader, enough for Logseq's whiteboard files.

/// Nesting limit: deeper input is rejected instead of overflowing the stack.
const MAX_DEPTH: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub enum Edn {
    /// `nil`, booleans, numbers and symbols, as written.
    Atom(String),
    Str(String),
    /// Without the leading `:`.
    Keyword(String),
    /// Vectors, lists and sets.
    Seq(Vec<Edn>),
    Map(Vec<(Edn, Edn)>),
}

impl Edn {
    /// Value of the keyword `key` in a map.
    pub fn get(&self, key: &str) -> Option<&Edn> {
        match self {
            Edn::Map(m) => m
                .iter()
                .find(|(k, _)| matches!(k, Edn::Keyword(k) if k == key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn str(&self) -> Option<&str> {
        match self {
            Edn::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn items(&self) -> &[Edn] {
        match self {
            Edn::Seq(v) => v,
            _ => &[],
        }
    }

    pub fn num(&self) -> Option<f64> {
        match self {
            Edn::Atom(a) => a.parse().ok(),
            _ => None,
        }
    }
}

pub fn parse(text: &str) -> Option<Edn> {
    Reader {
        chars: text.chars().peekable(),
    }
    .value(0)
}

struct Reader<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        while let Some(&c) = self.chars.peek() {
            if c == ';' {
                self.chars.by_ref().find(|&c| c == '\n');
            } else if c.is_whitespace() || c == ',' {
                self.chars.next();
            } else {
                break;
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<Edn> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_space();
        Some(match self.chars.next()? {
            '"' => Edn::Str(self.string()?),
            ':' => Edn::Keyword(self.token()),
            '[' => Edn::Seq(self.seq(']', depth)?),
            '(' => Edn::Seq(self.seq(')', depth)?),
            '{' => self.map(depth)?,
            '#' => match self.chars.peek()? {
                '{' => {
                    self.chars.next();
                    Edn::Seq(self.seq('}', depth)?)
                }
                '_' => {
                    self.chars.next();
                    self.value(depth + 1)?;
                    self.value(depth + 1)?
                }
                // Namespaced map `#:block{...}`; its keys keep their short names.
                ':' => {
                    self.token();
                    self.value(depth + 1)?
                }
                // Tagged literal (`#uuid "..."`): the value alone.
                _ => {
                    self.token();
                    self.value(depth + 1)?
                }
            },
            '\\' => Edn::Atom(self.chars.next()?.to_string() + &self.token()),
            ']' | ')' | '}' => return None,
            c => Edn::Atom(c.to_string() + &self.token()),
        })
    }

    fn token(&mut self) -> String {
        let mut out = String::new();
        while let Some(&c) = self.chars.peek() {
            if c.is_whitespace() || ",()[]{}\";".contains(c) {
                break;
            }
            out.push(c);
            self.chars.next();
        }
        out
    }

    fn string(&mut self) -> Option<String> {
        let mut out = String::new();
        loop {
            match self.chars.next()? {
                '"' => return Some(out),
                '\\' => match self.chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => {}
                    'u' => {
                        let hex: String = self.chars.by_ref().take(4).collect();
                        out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                    }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
    }

    fn seq(&mut self, close: char, depth: usize) -> Option<Vec<Edn>> {
        let mut out = Vec::new();
        loop {
            self.skip_space();
            if self.chars.peek() == Some(&close) {
                self.chars.next();
                return Some(out);
            }
            out.push(self.value(depth + 1)?);
        }
    }

    fn map(&mut self, depth: usize) -> Option<Edn> {
        let items = self.seq('}', depth)?;
        let mut pairs = Vec::with_capacity(items.len() / 2);
        let mut it = items.into_iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            pairs.push((k, v));
        }
        Some(Edn::Map(pairs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values() {
        let v = parse("{:a [1 2.5 \"x\\n\\\"y\"] , :b/c #uuid \"u\" ; note\n :d #{nil} :e #_ 1 2}")
            .unwrap();
        assert_eq!(v.get("a").unwrap().items()[1].num(), Some(2.5));
        assert_eq!(v.get("a").unwrap().items()[2].str(), Some("x\n\"y"));
        assert_eq!(v.get("b/c").unwrap().str(), Some("u"));
        assert_eq!(v.get("e").unwrap().num(), Some(2.0));
        for bad in ["{", "\"", "[}", "", &"[".repeat(10_000)] {
            assert_eq!(parse(bad), None);
        }
    }
}
