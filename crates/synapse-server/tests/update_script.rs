//! `scripts/update.sh` against a scratch git repository and a fake `cargo`, called through a
//! symlink as in the documented install.
#![cfg(target_os = "linux")]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Install {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Install {
    /// `origin` (branches `main` and, checked out by default, `development`), the clone in
    /// `src`, the symlink `scripts/update.sh` and a fake toolchain in `home`.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let origin = root.join("origin");
        std::fs::create_dir_all(origin.join("scripts")).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/update.sh");
        std::fs::copy(script, origin.join("scripts/update.sh")).unwrap();
        std::fs::write(origin.join("version"), "one").unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "-qm", "one"]);
        git(&origin, &["checkout", "-qb", "development"]);
        std::fs::write(origin.join("version"), "unreleased").unwrap();
        git(&origin, &["commit", "-qam", "unreleased"]);
        git(&root, &["clone", "-q", "origin", "src"]);

        std::fs::create_dir(root.join("scripts")).unwrap();
        symlink("../src/scripts/update.sh", root.join("scripts/update.sh")).unwrap();
        std::fs::create_dir_all(root.join("home/.cargo/bin")).unwrap();
        executable(
            &root.join("home/.cargo/bin/cargo"),
            "#!/bin/sh\nset -e\n[ \"$*\" = 'build --release --locked -p synapse-server' ]\n\
             [ ! -e \"$HOME/broken\" ]\nmkdir -p target/release\n\
             cp version target/release/synapse-server\n",
        );
        Self { _tmp: tmp, root }
    }

    fn release(&self, version: &str) {
        let origin = self.root.join("origin");
        git(&origin, &["checkout", "-q", "main"]);
        std::fs::write(origin.join("version"), version).unwrap();
        git(&origin, &["commit", "-qam", version]);
    }

    fn update(&self) -> (i32, String) {
        let out = Command::new(self.root.join("scripts/update.sh"))
            .current_dir("/")
            .env("HOME", self.root.join("home"))
            .env("SYNAPSE_BIN_DIR", self.root.join("bin"))
            .env_remove("SYNAPSE_REPO_DIR")
            .env_remove("SYNAPSE_UPDATE_BRANCH")
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), log)
    }

    fn installed(&self) -> String {
        std::fs::read_to_string(self.root.join("bin/synapse-server")).unwrap()
    }
}

#[test]
fn updates_through_the_symlink_and_builds_the_released_branch() {
    let i = Install::new();
    let (code, log) = i.update();
    assert_eq!(code, 0, "{log}");
    assert_eq!(i.installed(), "one", "not the default branch");
    assert_eq!(i.update().0, 10, "already up to date");
    i.release("two");
    assert_eq!(i.update().0, 0);
    assert_eq!(i.installed(), "two");
}

#[test]
fn a_failed_build_is_retried_by_the_next_run() {
    let i = Install::new();
    assert_eq!(i.update().0, 0);
    i.release("two");
    std::fs::write(i.root.join("home/broken"), "").unwrap();
    for _ in 0..2 {
        let (code, log) = i.update();
        assert!(code != 0 && code != 10, "{code}: {log}");
        assert!(log.contains("FAILED"), "{log}");
        assert_eq!(i.installed(), "one", "the old binary is untouched");
    }
    std::fs::remove_file(i.root.join("home/broken")).unwrap();
    let (code, log) = i.update();
    assert_eq!(code, 0, "{log}");
    assert_eq!(i.installed(), "two");
    assert_eq!(i.update().0, 10);
}

#[test]
fn local_commits_are_never_built() {
    let i = Install::new();
    assert_eq!(i.update().0, 0);
    let src = i.root.join("src");
    std::fs::write(src.join("version"), "local").unwrap();
    git(&src, &["commit", "-qam", "local"]);
    std::fs::remove_file(i.root.join("bin/synapse-server")).unwrap();
    let (code, log) = i.update();
    assert_eq!(code, 1, "{log}");
    assert!(log.contains("local commits"), "{log}");
}
