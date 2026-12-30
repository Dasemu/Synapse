use serde::Deserialize;

use crate::{Result, client};

/// Which package of a release this device needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    Android,
}

impl Platform {
    /// The one this code was built for. None where no package is published.
    pub fn current() -> Option<Platform> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Platform::Linux)
        } else if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Platform::Windows)
        } else if cfg!(all(target_os = "android", target_arch = "aarch64")) {
            Some(Platform::Android)
        } else {
            None
        }
    }

    /// The file `release.yml` attaches for it.
    fn package(self, version: &str) -> String {
        let suffix = match self {
            Platform::Linux => "linux-x86_64.tar.gz",
            Platform::Windows => "windows-x64.zip",
            Platform::Android => "android-arm64.apk",
        };
        format!("synapse-v{version}-{suffix}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Web page of the release, for who installs it by hand.
    pub page_url: String,
    /// The package of this platform. None if the release has none (yet) or it cannot be
    /// verified: then the app can only tell the user.
    pub asset: Option<Asset>,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// `X.Y.Z`, with or without a leading `v`.
fn parse(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut next = || parts.next()?.parse().ok();
    let parsed = [next()?, next()?, next()?];
    parts.next().is_none().then_some(parsed)
}

/// The latest release at `url`, if it is newer than `current`. A version that is not `X.Y.Z`,
/// on either side, is never an update.
pub async fn latest(
    url: &str,
    current: &str,
    platform: Option<Platform>,
) -> Result<Option<Release>> {
    let release: ApiRelease = client()?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let (Some(new), Some(old)) = (parse(&release.tag_name), parse(current)) else {
        return Ok(None);
    };
    if new <= old {
        return Ok(None);
    }
    let version = new.map(|n| n.to_string()).join(".");
    let asset = platform.and_then(|platform| {
        let name = platform.package(&version);
        let found = release.assets.into_iter().find(|a| a.name == name)?;
        let sha256 = found.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();
        Some(Asset {
            name,
            url: found.browser_download_url,
            size: found.size,
            sha256,
        })
    });
    Ok(Some(Release {
        version,
        page_url: release.html_url,
        asset,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn serve(tag: &str, assets: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "tag_name": tag, "html_url": "https://example.test/release", "assets": assets,
        });
        Mock::given(path("/latest"))
            .and(header("user-agent", "Synapse"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        server
    }

    async fn check(server: &MockServer, current: &str) -> Option<Release> {
        let url = format!("{}/latest", server.uri());
        latest(&url, current, Some(Platform::Linux)).await.unwrap()
    }

    #[tokio::test]
    async fn offers_a_newer_release_with_the_package_of_the_platform() {
        let server = serve(
            "v1.10.0",
            serde_json::json!([
                {"name": "synapse-v1.10.0-windows-x64.zip", "browser_download_url": "w", "size": 1,
                 "digest": "sha256:aa"},
                {"name": "synapse-v1.10.0-linux-x86_64.tar.gz", "browser_download_url": "l",
                 "size": 2, "digest": "sha256:BB"},
            ]),
        )
        .await;
        let release = check(&server, "1.9.3").await.unwrap();
        assert_eq!(release.version, "1.10.0");
        let asset = release.asset.unwrap();
        assert_eq!((asset.url.as_str(), asset.sha256.as_str()), ("l", "bb"));
    }

    #[tokio::test]
    async fn ignores_the_same_an_older_or_an_unreadable_version() {
        let server = serve("v1.4.0", serde_json::json!([])).await;
        for current in ["1.4.0", "1.4.1", "2.0.0", "", "dev", "1.3"] {
            assert_eq!(check(&server, current).await, None, "{current}");
        }
    }

    #[tokio::test]
    async fn without_a_verifiable_package_there_is_only_the_page() {
        let server = serve(
            "v2.0.0",
            serde_json::json!([{"name": "synapse-v2.0.0-linux-x86_64.tar.gz",
                                "browser_download_url": "l", "size": 2}]),
        )
        .await;
        let release = check(&server, "1.0.0").await.unwrap();
        assert_eq!(release.asset, None);
        assert_eq!(release.page_url, "https://example.test/release");
    }
}
