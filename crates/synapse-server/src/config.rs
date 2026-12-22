use crate::tokens::{self, NamedToken, Service};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    /// Bearer tokens with full access (`SYNAPSE_AUTH_TOKEN`, comma separated).
    pub auth_tokens: Vec<String>,
    /// Tokens limited to some graphs and/or to reading (`SYNAPSE_TOKENS`,
    /// `SYNAPSE_TOKENS_FILE`).
    pub tokens: Vec<NamedToken>,
    /// Token for `/admin/update`; the endpoint is disabled when unset.
    pub update_token: Option<String>,
    pub update_script: PathBuf,
    /// Ops whose HLC is further ahead of the server clock than this are rejected.
    pub max_clock_skew: Duration,
    /// Largest blob a client may upload; `None` = unlimited.
    pub max_blob_bytes: Option<u64>,
    /// Disk space for the blobs of each graph; `None` = unlimited.
    pub blob_quota_bytes: Option<u64>,
    /// Age at which unreferenced blobs and abandoned uploads are deleted; `None` = never.
    pub blob_gc_grace: Option<Duration>,
    /// MCP endpoint (`/v1/graphs/{id}/mcp`); disabled when `None`.
    pub mcp: Option<McpConfig>,
}

impl Default for Config {
    /// The defaults of `from_env`; `data_dir` and a token still have to be set.
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 7878)),
            data_dir: PathBuf::new(),
            auth_tokens: Vec::new(),
            tokens: Vec::new(),
            update_token: None,
            update_script: "/opt/synapse/scripts/update.sh".into(),
            max_clock_skew: Duration::from_secs(600),
            max_blob_bytes: None,
            blob_quota_bytes: None,
            blob_gc_grace: Some(Duration::from_secs(3600 * DEFAULT_BLOB_GC_GRACE_HOURS)),
            mcp: None,
        }
    }
}

/// MCP over Streamable HTTP (`docs/mcp.md`).
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Bearer tokens for every graph (`SYNAPSE_MCP_TOKEN`, comma separated), separate from
    /// sync. May be empty when `Config::tokens` has MCP tokens.
    pub tokens: Vec<String>,
    /// Expose the write tools (`SYNAPSE_MCP_ALLOW_WRITE=1`), except to read-only tokens.
    pub allow_write: bool,
    /// Accepted `Host` headers (`SYNAPSE_MCP_ALLOWED_HOSTS`); empty = any host.
    pub allowed_hosts: Vec<String>,
}

pub const MIN_TOKEN_LEN: usize = 16;

/// Long enough for a device that uploads blobs, goes offline and pushes their ops days later.
pub const DEFAULT_BLOB_GC_GRACE_HOURS: u64 = 7 * 24;

/// Loopback only, like the MCP SDK default (set `SYNAPSE_MCP_ALLOWED_HOSTS` behind a proxy).
pub const DEFAULT_MCP_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(|k| std::env::var(k).ok())
    }

    fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let num = |k: &str| -> Result<Option<u64>, String> {
            var(k)
                .map(|v| v.trim().parse::<u64>())
                .transpose()
                .map_err(|e| format!("{k}: {e}"))
        };
        let list = |v: String| -> Vec<String> {
            v.split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        };
        // 0 = unlimited, like an unset variable.
        let mib = |k: &str| -> Result<Option<u64>, String> {
            Ok(num(k)?
                .filter(|n| *n > 0)
                .map(|n| n.saturating_mul(1 << 20)))
        };
        let defaults = Self::default();

        let mut tokens = var("SYNAPSE_TOKENS")
            .map(|v| tokens::parse_env(&v))
            .transpose()?
            .unwrap_or_default();
        if let Some(path) = var("SYNAPSE_TOKENS_FILE") {
            let path = path.trim();
            let json = std::fs::read_to_string(path)
                .map_err(|e| format!("SYNAPSE_TOKENS_FILE={path:?}: {e}"))?;
            tokens.extend(
                tokens::parse_file(&json)
                    .map_err(|e| format!("SYNAPSE_TOKENS_FILE={path:?}: {e}"))?,
            );
        }

        let mcp_tokens = var("SYNAPSE_MCP_TOKEN").map(list);
        let mcp =
            (mcp_tokens.is_some() || tokens.iter().any(|t| t.service == Service::Mcp)).then(|| {
                McpConfig {
                    tokens: mcp_tokens.unwrap_or_default(),
                    allow_write: var("SYNAPSE_MCP_ALLOW_WRITE")
                        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes")),
                    allowed_hosts: match var("SYNAPSE_MCP_ALLOWED_HOSTS") {
                        Some(h) if h.trim() == "*" => Vec::new(),
                        Some(h) => list(h),
                        None => DEFAULT_MCP_HOSTS.iter().map(|h| h.to_string()).collect(),
                    },
                }
            });
        let cfg = Self {
            bind: match var("SYNAPSE_BIND") {
                Some(b) => b.parse().map_err(|e| format!("SYNAPSE_BIND={b:?}: {e}"))?,
                None => defaults.bind,
            },
            data_dir: var("SYNAPSE_DATA_DIR")
                .ok_or("SYNAPSE_DATA_DIR is required")?
                .into(),
            auth_tokens: var("SYNAPSE_AUTH_TOKEN").map(list).unwrap_or_default(),
            tokens,
            update_token: var("SYNAPSE_UPDATE_TOKEN"),
            update_script: var("SYNAPSE_UPDATE_SCRIPT")
                .map_or(defaults.update_script, PathBuf::from),
            max_clock_skew: num("SYNAPSE_MAX_CLOCK_SKEW_MINUTES")?
                .map_or(defaults.max_clock_skew, |m| {
                    Duration::from_secs(m.saturating_mul(60))
                }),
            max_blob_bytes: mib("SYNAPSE_MAX_BLOB_MB")?,
            blob_quota_bytes: mib("SYNAPSE_BLOB_QUOTA_MB")?,
            blob_gc_grace: match num("SYNAPSE_BLOB_GC_GRACE_HOURS")? {
                None => defaults.blob_gc_grace,
                Some(0) => None,
                Some(h) => Some(Duration::from_secs(h.saturating_mul(3600))),
            },
            mcp,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        let has = |s: Service| self.tokens.iter().any(|t| t.service == s);
        if self.auth_tokens.is_empty() && !has(Service::Sync) {
            return Err(
                "no sync token configured: set SYNAPSE_AUTH_TOKEN, SYNAPSE_TOKENS or \
                 SYNAPSE_TOKENS_FILE"
                    .into(),
            );
        }
        if let Some(m) = &self.mcp
            && m.tokens.is_empty()
            && !has(Service::Mcp)
        {
            return Err("SYNAPSE_MCP_TOKEN has no token".into());
        }
        if let Some(m) = &self.mcp
            && m.tokens.iter().any(|t| self.auth_tokens.contains(t))
        {
            return Err("SYNAPSE_MCP_TOKEN must differ from the sync tokens".into());
        }
        let mcp_tokens = self.mcp.iter().flat_map(|m| m.tokens.iter());
        for t in self
            .auth_tokens
            .iter()
            .chain(self.update_token.iter())
            .chain(mcp_tokens.clone())
        {
            if t.len() < MIN_TOKEN_LEN {
                return Err(format!(
                    "tokens must be at least {MIN_TOKEN_LEN} characters"
                ));
            }
        }
        // A named token that is also a shared one would have two different rights.
        let mut hashes: HashSet<blake3::Hash> = self
            .auth_tokens
            .iter()
            .chain(mcp_tokens)
            .map(|t| blake3::hash(t.as_bytes()))
            .collect();
        let mut names = HashSet::new();
        for t in &self.tokens {
            if t.name.trim().is_empty() || !names.insert(&t.name) {
                return Err(format!("token name {:?} is empty or repeated", t.name));
            }
            if !hashes.insert(t.hash) {
                return Err(format!("token {:?} is configured twice", t.name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbb";

    fn config(vars: &[(&str, &str)]) -> Result<Config, String> {
        Config::from_vars(|k| {
            let own = vars.iter().find(|(n, _)| *n == k);
            own.map(|(_, v)| v.to_string())
                .or_else(|| (k == "SYNAPSE_DATA_DIR").then(|| "/data".into()))
        })
    }

    #[test]
    fn legacy_configuration_is_unlimited() {
        let c = config(&[("SYNAPSE_AUTH_TOKEN", &format!("{A},{B}"))]).unwrap();
        assert_eq!(c.auth_tokens, [A, B]);
        assert_eq!((c.max_blob_bytes, c.blob_quota_bytes), (None, None));
        assert_eq!(c.blob_gc_grace, Some(Duration::from_secs(7 * 24 * 3600)));
        assert!(c.mcp.is_none() && c.tokens.is_empty());
        assert!(config(&[]).is_err(), "some token is required");
    }

    #[test]
    fn named_tokens_from_env_and_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tokens.json");
        let hash = blake3::hash(B.as_bytes()).to_hex();
        std::fs::write(
            &file,
            format!(
                r#"{{"tokens":[{{"name":"bot","hash":"{hash}","graphs":["main"],
                    "access":"read-only","service":"mcp"}}]}}"#
            ),
        )
        .unwrap();
        let file = file.to_str().unwrap();
        let env = format!("laptop:rw:main:{A}");
        let c = config(&[("SYNAPSE_TOKENS", &env), ("SYNAPSE_TOKENS_FILE", file)]).unwrap();
        assert_eq!(c.tokens.len(), 2);
        assert!(c.mcp.is_some(), "an MCP token enables the endpoint");
        // MCP tokens alone cannot sync; the same token cannot have two entries.
        assert!(config(&[("SYNAPSE_TOKENS_FILE", file)]).is_err());
        let vars = [("SYNAPSE_TOKENS", env.as_str()), ("SYNAPSE_AUTH_TOKEN", A)];
        assert!(config(&vars).unwrap_err().contains("twice"));
        assert!(config(&[("SYNAPSE_TOKENS_FILE", "/nonexistent")]).is_err());
    }

    #[test]
    fn limits() {
        let c = config(&[
            ("SYNAPSE_AUTH_TOKEN", A),
            ("SYNAPSE_MAX_BLOB_MB", "5"),
            ("SYNAPSE_BLOB_QUOTA_MB", "0"),
            ("SYNAPSE_BLOB_GC_GRACE_HOURS", "0"),
        ])
        .unwrap();
        assert_eq!(c.max_blob_bytes, Some(5 << 20));
        assert_eq!((c.blob_quota_bytes, c.blob_gc_grace), (None, None));
        let bad = [("SYNAPSE_AUTH_TOKEN", A), ("SYNAPSE_MAX_BLOB_MB", "5G")];
        assert!(config(&bad).unwrap_err().contains("SYNAPSE_MAX_BLOB_MB"));
    }
}
