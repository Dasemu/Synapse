//! Desktop: the release package replaces the files of the running bundle, and the app starts
//! again once this process has ended. Only files of the package are touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Error, Result};

/// Scratch directory inside the bundle: same file system, so replacing is a rename.
const WORK: &str = ".synapse-update";

fn executable() -> &'static str {
    if cfg!(windows) {
        "synapse.exe"
    } else {
        "synapse"
    }
}

/// Whether the app at `bundle` can replace itself: it looks like an unpacked release and
/// this user may write to it. Not the case for one installed system-wide.
pub fn can_apply(bundle: &Path) -> bool {
    if !bundle.join(executable()).is_file() || !bundle.join("data").is_dir() {
        return false;
    }
    [bundle.to_path_buf(), bundle.join("data")]
        .iter()
        .all(|dir| {
            let probe = dir.join(".synapse-write-test");
            let ok = fs::File::create(&probe).is_ok();
            let _ = fs::remove_file(&probe);
            ok
        })
}

/// Removes what an earlier update left behind.
pub fn clean_up(bundle: &Path) {
    let _ = fs::remove_dir_all(bundle.join(WORK));
}

/// Installs the downloaded `package` over `bundle`. The caller must then quit: the app starts
/// again when the process `pid` has ended. On Linux the files are replaced before returning; on
/// Windows, where files in use cannot be replaced, after the app has quit.
pub fn apply(package: &Path, bundle: &Path, pid: u32) -> Result<()> {
    let staged = unpack(package, bundle)?;
    finish(&staged, bundle, pid)
}

fn unpack(package: &Path, bundle: &Path) -> Result<PathBuf> {
    clean_up(bundle);
    let staged = bundle.join(WORK).join("new");
    fs::create_dir_all(&staged)?;
    // `tar` is part of Windows 10 and later, and reads zip files there. The full path: another
    // `tar` earlier in PATH (Git's) does not.
    let tar = match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => PathBuf::from(root).join("System32").join("tar.exe"),
        _ => PathBuf::from("tar"),
    };
    let mut command = Command::new(tar);
    command.arg("-xf").arg(package).arg("-C").arg(&staged);
    hide_window(&mut command);
    let status = command.status()?;
    if !status.success() || !staged.join(executable()).is_file() {
        clean_up(bundle);
        return Err(Error::Invalid(
            "the downloaded package cannot be unpacked".into(),
        ));
    }
    Ok(staged)
}

#[cfg(not(windows))]
fn finish(staged: &Path, bundle: &Path, pid: u32) -> Result<()> {
    replace(staged, bundle)?;
    // Waits for this process, so that only one instance runs.
    Command::new("sh")
        .args([
            "-c",
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$2""#,
            "sh",
        ])
        .arg(pid.to_string())
        .arg(bundle.join(executable()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Moves every file of `staged` over the one in `bundle`, keeping the replaced ones aside: if
/// one cannot be moved, all are put back. Renaming leaves the running process its old files.
#[cfg(not(windows))]
fn replace(staged: &Path, bundle: &Path) -> Result<()> {
    let old = bundle.join(WORK).join("old");
    let mut done: Vec<PathBuf> = Vec::new();
    let result = files(staged, Path::new("")).and_then(|all| {
        for file in all {
            let target = bundle.join(&file);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.symlink_metadata().is_ok() {
                let aside = old.join(&file);
                if let Some(parent) = aside.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&target, aside)?;
            }
            done.push(file.clone());
            fs::rename(staged.join(&file), target)?;
        }
        Ok(())
    });
    if result.is_err() {
        for file in done.iter().rev() {
            let aside = old.join(file);
            if aside.symlink_metadata().is_ok() {
                let _ = fs::rename(aside, bundle.join(file));
            } else {
                let _ = fs::remove_file(bundle.join(file));
            }
        }
    }
    result
}

/// Relative paths of the files under `root`.
#[cfg(not(windows))]
fn files(root: &Path, at: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root.join(at))? {
        let entry = entry?;
        let path = at.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            found.extend(files(root, &path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

#[cfg(windows)]
fn finish(staged: &Path, bundle: &Path, pid: u32) -> Result<()> {
    let script = bundle.join(WORK).join("apply.ps1");
    fs::write(&script, include_str!("apply.ps1"))?;
    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-ProcessId")
        .arg(pid.to_string())
        .arg("-Staged")
        .arg(staged)
        .arg("-Bundle")
        .arg(bundle)
        // Not inside the bundle: that would keep the directory in use.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_window(&mut command);
    command.spawn()?;
    Ok(())
}

fn hide_window(_command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        _command.creation_flags(CREATE_NO_WINDOW);
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, content: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(root: &Path, name: &str) -> String {
        fs::read_to_string(root.join(name)).unwrap()
    }

    /// A bundle with a user's own file next to it, and a package of the next version.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (bundle, next) = (dir.path().join("app"), dir.path().join("next"));
        write(&bundle, "synapse", "old");
        write(&bundle, "data/a", "old a");
        write(&bundle, "notes.txt", "mine");
        write(&next, "synapse", "new");
        write(&next, "data/a", "new a");
        write(&next, "lib/b", "new b");
        let package = dir.path().join("p.tar.gz");
        let status = Command::new("tar")
            .arg("-czf")
            .arg(&package)
            .arg("-C")
            .arg(&next)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        (dir, bundle, package)
    }

    #[test]
    fn replaces_the_files_of_the_package_and_no_others() {
        let (_dir, bundle, package) = setup();
        assert!(can_apply(&bundle));
        let staged = unpack(&package, &bundle).unwrap();
        replace(&staged, &bundle).unwrap();
        assert_eq!(read(&bundle, "synapse"), "new");
        assert_eq!(read(&bundle, "data/a"), "new a");
        assert_eq!(read(&bundle, "lib/b"), "new b");
        assert_eq!(read(&bundle, "notes.txt"), "mine");
        clean_up(&bundle);
        assert!(!bundle.join(WORK).exists());
    }

    #[test]
    fn puts_everything_back_if_a_file_cannot_be_replaced() {
        let (_dir, bundle, package) = setup();
        // A file where the package needs a directory.
        write(&bundle, "lib", "in the way");
        let staged = unpack(&package, &bundle).unwrap();
        assert!(replace(&staged, &bundle).is_err());
        assert_eq!(read(&bundle, "synapse"), "old");
        assert_eq!(read(&bundle, "data/a"), "old a");
    }

    #[test]
    fn refuses_a_broken_package_and_a_directory_that_is_not_a_bundle() {
        let (dir, bundle, _) = setup();
        let broken = dir.path().join("broken.tar.gz");
        fs::write(&broken, "no").unwrap();
        assert!(unpack(&broken, &bundle).is_err());
        assert_eq!(read(&bundle, "synapse"), "old");
        assert!(!can_apply(dir.path()));
    }
}
