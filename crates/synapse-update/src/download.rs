use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ring::digest::{Context, SHA256};

use crate::{Asset, Error, Result, client};

/// Downloads `asset` into `dir` and checks its size and SHA-256: the file only gets its name
/// once it is the published one. `received` counts the bytes so far.
pub async fn download(asset: &Asset, dir: &Path, received: &AtomicU64) -> Result<PathBuf> {
    received.store(0, Ordering::Relaxed);
    // The name comes from the server: a plain file name only.
    if Path::new(&asset.name).file_name() != Some(asset.name.as_ref()) {
        return Err(Error::Invalid(format!("bad package name {:?}", asset.name)));
    }
    std::fs::create_dir_all(dir)?;
    let target = dir.join(&asset.name);
    let partial = dir.join(format!("{}.part", asset.name));
    let result = fetch(asset, &partial, received).await;
    match result {
        Ok(()) => {
            std::fs::rename(&partial, &target)?;
            Ok(target)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

async fn fetch(asset: &Asset, partial: &Path, received: &AtomicU64) -> Result<()> {
    let mut response = client()?.get(&asset.url).send().await?.error_for_status()?;
    let mut file = File::create(partial)?;
    let mut hash = Context::new(&SHA256);
    let mut size = 0u64;
    let corrupt = || Error::Invalid("the download does not match the published file".into());
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        if size > asset.size {
            return Err(corrupt());
        }
        hash.update(&chunk);
        file.write_all(&chunk)?;
        received.store(size, Ordering::Relaxed);
    }
    file.sync_all()?;
    let digest: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if size != asset.size || digest != asset.sha256 {
        return Err(corrupt());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // SHA-256 of "new version".
    const SHA: &str = "4ee79ef1a4dda7f4a7ad5ed1b5b1ab1b2ed7f7e4c4ff24f4eeb4c1b1f0c5d6a0";

    fn sha(data: &[u8]) -> String {
        ring::digest::digest(&SHA256, data)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    async fn server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(path("/p"))
            .respond_with(ResponseTemplate::new(200).set_body_string("new version"))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn keeps_only_the_published_file() {
        let server = server().await;
        let dir = tempfile::tempdir().unwrap();
        let received = AtomicU64::new(0);
        let mut asset = Asset {
            name: "p.tar.gz".into(),
            url: format!("{}/p", server.uri()),
            size: 11,
            sha256: sha(b"new version"),
        };
        let file = download(&asset, dir.path(), &received).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new version");
        assert_eq!(received.load(Ordering::Relaxed), 11);
        std::fs::remove_file(file).unwrap();

        for (size, sha256) in [
            (11, SHA.to_string()),
            (10, sha(b"new version")),
            (12, sha(b"new version")),
        ] {
            (asset.size, asset.sha256) = (size, sha256);
            assert!(download(&asset, dir.path(), &received).await.is_err());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
        asset.name = "../p".into();
        assert!(download(&asset, dir.path(), &received).await.is_err());
    }
}
