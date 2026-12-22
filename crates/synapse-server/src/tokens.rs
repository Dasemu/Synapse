//! Named access tokens (`SYNAPSE_TOKENS`, `SYNAPSE_TOKENS_FILE`): each has a graph allow-list,
//! read-only or read-write access, and works for either sync or MCP. See `docs/server.md`.

use crate::config::MIN_TOKEN_LEN;
use serde::Deserialize;
use std::collections::HashSet;
use synapse_sync::protocol::is_valid_graph_id;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    /// The sync protocol and the read API.
    #[default]
    Sync,
    /// The MCP endpoint only.
    Mcp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamedToken {
    /// Shown in the logs.
    pub name: String,
    /// blake3 of the token: the token itself is never kept.
    pub hash: blake3::Hash,
    /// `None` = every graph.
    pub graphs: Option<HashSet<String>>,
    pub write: bool,
    pub service: Service,
}

/// blake3 hex digest of a token, as stored in the tokens file.
pub fn hash_token(token: &str) -> Result<blake3::Hash, String> {
    if token.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "tokens must be at least {MIN_TOKEN_LEN} characters"
        ));
    }
    Ok(blake3::hash(token.as_bytes()))
}

fn graph_list<'a>(ids: impl Iterator<Item = &'a str>) -> Result<Option<HashSet<String>>, String> {
    let ids: HashSet<String> = ids.map(str::to_string).collect();
    if ids.is_empty() {
        return Err("no graphs (use \"*\" for all)".into());
    }
    if ids.contains("*") {
        return if ids.len() == 1 {
            Ok(None)
        } else {
            Err("\"*\" cannot be combined with graph ids".into())
        };
    }
    match ids.iter().find(|g| !is_valid_graph_id(g)) {
        Some(bad) => Err(format!("invalid graph id {bad:?}")),
        None => Ok(Some(ids)),
    }
}

/// Parses `SYNAPSE_TOKENS`: comma separated `name:access:graphs:token`, where access is `ro`,
/// `rw`, `mcp-ro` or `mcp-rw` and graphs is `*` or ids joined with `+`. Errors name the entry
/// by position, never by content (it holds a secret).
pub fn parse_env(value: &str) -> Result<Vec<NamedToken>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .enumerate()
        .map(|(i, entry)| {
            let parse = || {
                let mut parts = entry.splitn(4, ':').map(str::trim);
                let mut next = || {
                    parts
                        .next()
                        .filter(|p| !p.is_empty())
                        .ok_or("expected name:access:graphs:token")
                };
                let (name, access, graphs, token) = (next()?, next()?, next()?, next()?);
                let (service, write) = match access {
                    "ro" => (Service::Sync, false),
                    "rw" => (Service::Sync, true),
                    "mcp-ro" => (Service::Mcp, false),
                    "mcp-rw" => (Service::Mcp, true),
                    _ => return Err("access must be ro, rw, mcp-ro or mcp-rw".to_string()),
                };
                Ok(NamedToken {
                    name: name.to_string(),
                    hash: hash_token(token)?,
                    graphs: graph_list(graphs.split('+'))?,
                    write,
                    service,
                })
            };
            parse().map_err(|e: String| format!("SYNAPSE_TOKENS entry {}: {e}", i + 1))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokensFile {
    tokens: Vec<FileEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    name: String,
    hash: String,
    graphs: Vec<String>,
    access: Access,
    #[serde(default)]
    service: Service,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Access {
    ReadOnly,
    ReadWrite,
}

/// Parses the JSON of `SYNAPSE_TOKENS_FILE`.
pub fn parse_file(json: &str) -> Result<Vec<NamedToken>, String> {
    let file: TokensFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
    file.tokens
        .into_iter()
        .map(|t| {
            let err = |e: String| format!("token {:?}: {e}", t.name);
            Ok(NamedToken {
                hash: blake3::Hash::from_hex(t.hash.trim()).map_err(|_| {
                    err("hash must be the output of `synapse-server hash-token`".into())
                })?,
                graphs: graph_list(t.graphs.iter().map(String::as_str)).map_err(err)?,
                write: matches!(t.access, Access::ReadWrite),
                service: t.service,
                name: t.name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "0123456789abcdef:with-colon";

    #[test]
    fn env_entries() {
        let v = parse_env(&format!("laptop:rw:*:{T}, bot:mcp-ro:main+work:{T}2,")).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "laptop");
        assert_eq!(v[0].hash, blake3::hash(T.as_bytes()));
        assert!(v[0].write && v[0].graphs.is_none() && v[0].service == Service::Sync);
        assert!(!v[1].write && v[1].service == Service::Mcp);
        assert_eq!(
            v[1].graphs,
            Some(HashSet::from(["main".into(), "work".into()]))
        );
        for bad in [
            format!("a:rw:{T}"),
            format!("a:admin:*:{T}"),
            format!("a:rw:../x:{T}"),
            format!("a:rw:*+main:{T}"),
            "a:rw:*:tooshort-secret".into(),
        ] {
            let e = parse_env(&bad).unwrap_err();
            assert!(e.contains("entry 1"), "{e}");
            assert!(!e.contains(T) && !e.contains("tooshort"), "leaks: {e}");
        }
    }

    #[test]
    fn file_entries() {
        let hash = hash_token(T).unwrap().to_hex();
        let v = parse_file(&format!(
            r#"{{"tokens": [
                {{"name": "phone", "hash": "{hash}", "graphs": ["main"], "access": "read-write"}},
                {{"name": "bot", "hash": "{hash}", "graphs": ["*"], "access": "read-only", "service": "mcp"}}
            ]}}"#
        ))
        .unwrap();
        assert!(v[0].write && v[0].service == Service::Sync);
        assert!(!v[1].write && v[1].graphs.is_none() && v[1].service == Service::Mcp);
        // Nothing defaults to more access: every restriction must be spelled out.
        for bad in [
            format!(r#"{{"name": "x", "hash": "{hash}", "access": "read-only"}}"#),
            format!(r#"{{"name": "x", "hash": "{hash}", "graphs": ["*"]}}"#),
            format!(r#"{{"name": "x", "hash": "{hash}", "graphs": [], "access": "read-only"}}"#),
            r#"{"name": "x", "hash": "abc", "graphs": ["*"], "access": "read-only"}"#.into(),
            format!(
                r#"{{"name": "x", "hash": "{hash}", "graphs": ["*"], "access": "read-only", "graph": "main"}}"#
            ),
        ] {
            assert!(
                parse_file(&format!(r#"{{"tokens": [{bad}]}}"#)).is_err(),
                "{bad}"
            );
        }
    }
}
