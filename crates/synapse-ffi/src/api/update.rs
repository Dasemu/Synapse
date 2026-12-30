//! Updates of the app itself (`synapse-update`, `docs/updates.md`).

use anyhow::{Context, Result, bail};
use flutter_rust_bridge::frb;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use synapse_update::{Asset, LATEST_RELEASE_URL, Platform, Release};
use tokio::runtime::Builder;

/// A release newer than the running app.
#[derive(Debug, Clone)]
pub struct AppRelease {
    pub version: String,
    /// Web page of the release, to download it by hand.
    pub page_url: String,
    /// Size in bytes of the package of this device; None if there is none to install.
    pub package_size: Option<u64>,
}

/// Looks for updates and installs them. Opaque to Dart.
pub struct Updater {
    /// The package of the release found by the last check.
    asset: Mutex<Option<Asset>>,
    received: AtomicU64,
}

impl Updater {
    #[frb(sync)]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Updater {
        Updater {
            asset: Mutex::new(None),
            received: AtomicU64::new(0),
        }
    }

    /// The latest release if it is newer than `current`.
    pub fn check(&self, current: String) -> Result<Option<AppRelease>> {
        let found: Option<Release> = runtime()?.block_on(synapse_update::latest(
            LATEST_RELEASE_URL,
            &current,
            Platform::current(),
        ))?;
        *self.asset.lock().unwrap_or_else(PoisonError::into_inner) =
            found.as_ref().and_then(|r| r.asset.clone());
        Ok(found.map(|r| AppRelease {
            version: r.version,
            page_url: r.page_url,
            package_size: r.asset.map(|a| a.size),
        }))
    }

    /// Downloads and verifies the package found by [`Updater::check`] into `dir` and returns
    /// its path. Follow it with [`Updater::received`].
    pub fn download(&self, dir: String) -> Result<String> {
        let asset = self
            .asset
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(asset) = asset else {
            bail!("there is no package to download");
        };
        let file = runtime()?.block_on(synapse_update::download(
            &asset,
            Path::new(&dir),
            &self.received,
        ))?;
        Ok(file.to_string_lossy().into_owned())
    }

    /// Bytes downloaded so far.
    #[frb(sync)]
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }
}

/// Whether the desktop app in `bundle` can replace itself.
#[frb(sync)]
pub fn can_apply_update(bundle: String) -> bool {
    synapse_update::can_apply(Path::new(&bundle))
}

/// Removes what an earlier update left in `bundle`.
pub fn clean_up_update(bundle: String) {
    synapse_update::clean_up(Path::new(&bundle));
}

/// Installs `package` over `bundle`. The app must quit right after: it starts again by itself.
pub fn apply_update(package: String, bundle: String) -> Result<()> {
    synapse_update::apply(Path::new(&package), Path::new(&bundle), std::process::id())?;
    Ok(())
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the update runtime")
}
