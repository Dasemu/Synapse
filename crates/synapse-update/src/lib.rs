//! Updates of the app from the releases of the repository (`docs/updates.md`): finds a newer
//! release, downloads the package of this platform and, on desktop, installs it over the
//! running bundle. Android installs the downloaded APK itself.

mod download;
mod install;
mod release;

pub use download::download;
pub use install::{apply, can_apply, clean_up};
pub use release::{Asset, Platform, Release, latest};

/// The latest published release, as GitHub serves it.
pub const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/Dasemu/Synapse/releases/latest";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not reach the update server: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// GitHub refuses requests without a user agent. Nothing about the user or the device is sent.
fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("Synapse")
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?)
}
