//! Synapse sync: wire protocol (`protocol`), HTTP transport and thin-client read API
//! (`Remote`), and the replicating `SyncClient` with a background loop. See `docs/sync.md`.

mod admin;
mod client;
pub mod encryption;
mod error;
pub mod protocol;
mod remote;
mod setup;
mod state;

pub use admin::{AdminReply, ServerAdmin};
pub use client::{BlobPolicy, SyncClient, SyncConfig, SyncHandle};
pub use encryption::{GraphKey, Keyset, MIN_PASSPHRASE_CHARS};
pub use error::{Error, Result};
pub use remote::{Remote, RemoteConfig};
pub use setup::{Unlocked, create_encrypted_graph, set_passphrase, unlock_graph};
pub use state::{
    Anchor, Cursors, SyncState, SyncStatus, allow_unencrypted, bind_encrypted,
    check_never_encrypted, check_unencrypted, encrypted_only,
};
