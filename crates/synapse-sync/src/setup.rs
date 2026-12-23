//! Setting up an encrypted graph: creating it, joining it from another device and changing its
//! passphrase. Only the wrapped key ever leaves the device.

use crate::encryption::{GraphKey, Keyset};
use crate::error::{Error, Result};
use crate::remote::{Remote, blocking};

/// The key of a graph and how it was obtained.
#[derive(Debug)]
pub struct Unlocked {
    pub key: GraphKey,
    /// The graph was created now; otherwise it existed and was opened.
    pub created: bool,
}

async fn wrap(key: &GraphKey, passphrase: &str) -> Result<Keyset> {
    let (key, passphrase) = (key.clone(), secret(passphrase));
    blocking(move || key.wrap(&passphrase)).await
}

async fn open(remote: &Remote, keyset: Keyset, text: &str) -> Result<GraphKey> {
    let (id, text) = (remote.config().graph_id.clone(), secret(text));
    blocking(move || GraphKey::unlock(&id, &keyset, &text)).await
}

fn secret(text: &str) -> synapse_crypto::Zeroizing<String> {
    synapse_crypto::Zeroizing::new(text.to_string())
}

/// Creates the encrypted graph of `remote`. If another device was faster and used the same
/// passphrase, joins that one: two devices never end up with two keys for a graph.
pub async fn create_encrypted_graph(remote: &Remote, passphrase: &str) -> Result<Unlocked> {
    let key = GraphKey::generate(&remote.config().graph_id)?;
    // First of all, so that a passphrase that is too short is refused before any request.
    let keyset = wrap(&key, passphrase).await?;
    let info = match remote.encrypted_info().await? {
        Some(info) => info,
        None => remote.create_encrypted(keyset).await?,
    };
    if info.keyset.key_id == key.key_id() {
        return Ok(Unlocked { key, created: true });
    }
    match open(remote, info.keyset, passphrase).await {
        Ok(key) => Ok(Unlocked {
            key,
            created: false,
        }),
        Err(Error::WrongPassphrase) => Err(Error::Encryption(
            "this graph is already encrypted with another passphrase: join it with that one, or \
             use another graph ID"
                .into(),
        )),
        Err(e) => Err(e),
    }
}

/// Opens an existing encrypted graph with its passphrase or recovery key.
pub async fn unlock_graph(remote: &Remote, secret: &str) -> Result<GraphKey> {
    let info = remote.encrypted_info().await?.ok_or_else(|| {
        Error::Encryption("there is no graph with this ID on the server yet".into())
    })?;
    open(remote, info.keyset, secret).await
}

/// Changes the passphrase: wraps the same data key again. A graph that is no longer on the
/// server is created again with the same key (the next sync uploads everything).
pub async fn set_passphrase(remote: &Remote, key: &GraphKey, passphrase: &str) -> Result<()> {
    let keyset = wrap(key, passphrase).await?;
    let other_key =
        || Error::Encryption("the graph on the server is encrypted with another key".into());
    let Some(info) = remote.encrypted_info().await? else {
        let created = remote.create_encrypted(keyset.clone()).await?;
        return if created.keyset == keyset {
            Ok(())
        } else if created.keyset.key_id == keyset.key_id {
            Err(changed_elsewhere())
        } else {
            Err(other_key())
        };
    };
    if info.keyset.key_id != key.key_id() {
        return Err(other_key());
    }
    match remote.replace_keyset(info.keyset_revision, keyset).await {
        Ok(_) => Ok(()),
        Err(Error::Status { status: 409, .. }) => Err(changed_elsewhere()),
        Err(e) => Err(e),
    }
}

fn changed_elsewhere() -> Error {
    Error::Encryption(
        "another device changed the passphrase at the same time. Try again if you still want \
         to change it"
            .into(),
    )
}
