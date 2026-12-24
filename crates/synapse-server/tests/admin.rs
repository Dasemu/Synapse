//! The update endpoint as the apps use it (`ServerAdmin`).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};
use synapse_server::{Config, RunningServer};
use synapse_sync::protocol::{UpdateState, UpdateStatus};
use synapse_sync::{AdminReply, ServerAdmin};

const TOKEN: &str = "test-token-0123456789abcdef";
const UPDATE: &str = "update-token-0123456789abcdef";

/// A server whose update script is `body`.
async fn server(dir: &Path, update_token: Option<&str>, body: &str) -> RunningServer {
    let script = dir.join("update.sh");
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.join("data"),
        auth_tokens: vec![TOKEN.into()],
        update_token: update_token.map(Into::into),
        update_script: script,
        ..Config::default()
    };
    synapse_server::start(&cfg).await.unwrap()
}

/// Polls until `done` accepts the status.
async fn wait_for(admin: &ServerAdmin, done: impl Fn(&UpdateStatus) -> bool) -> UpdateStatus {
    let start = Instant::now();
    loop {
        let reply = admin.status(UPDATE).await.unwrap();
        let AdminReply::Status(status) = reply else {
            panic!("{reply:?}");
        };
        if done(&status) {
            return status;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{status:?}");
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_version_progress_and_result() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let body = format!(
        "echo building\nwhile [ ! -e '{}' ]; do sleep 0.1; done\necho broken\nexit 1",
        go.display()
    );
    let server = server(dir.path(), Some(UPDATE), &body).await;
    let admin = ServerAdmin::new(&format!("http://{}/", server.addr)).unwrap();
    assert_eq!(admin.version().await.unwrap(), env!("CARGO_PKG_VERSION"));
    assert_eq!(
        admin.start(TOKEN).await.unwrap(),
        AdminReply::Unauthorized,
        "a sync token must not update the server"
    );
    assert!(matches!(
        admin.start(UPDATE).await.unwrap(),
        AdminReply::Status(s) if s.state == UpdateState::Running
    ));
    // The output shows while the script runs.
    wait_for(&admin, |s| {
        s.state == UpdateState::Running && s.log_tail.contains("building")
    })
    .await;
    // Another device asking meanwhile sees the same run.
    assert!(matches!(
        admin.start(UPDATE).await.unwrap(),
        AdminReply::Status(s) if s.state == UpdateState::Running
    ));
    std::fs::write(&go, "").unwrap();
    let end = wait_for(&admin, |s| s.state != UpdateState::Running).await;
    assert_eq!(end.state, UpdateState::Failed);
    assert_eq!(end.exit_code, Some(1));
    assert!(end.log_tail.contains("broken"));
    assert_eq!(admin.start(UPDATE).await.unwrap(), AdminReply::RateLimited);
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_and_unreachable() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), None, "exit 0").await;
    let admin = ServerAdmin::new(&format!("http://{}", server.addr)).unwrap();
    assert_eq!(admin.status(UPDATE).await.unwrap(), AdminReply::Disabled);
    // Port 1 has no listener.
    let gone = ServerAdmin::new("http://127.0.0.1:1").unwrap();
    assert_eq!(gone.status(UPDATE).await.unwrap(), AdminReply::Unreachable);
    assert!(gone.version().await.is_err());
}
