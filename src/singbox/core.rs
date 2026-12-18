use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};

use super::command::{TemporaryChild, run_until_exit, spawn_singbox};

pub(crate) const VERSION: &str = env!("KVN_SING_BOX_VERSION");
pub(crate) const BUNDLED: bool = cfg!(feature = "bundled-core");
const INSTALLED_CORE: &str = "/usr/lib/kvn/cores/sing-box";

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

fn configured_path() -> Result<PathBuf> {
    if BUNDLED {
        return Ok(bundled_path(
            &std::env::current_exe().context("Failed to locate the kvn executable")?,
        ));
    }
    Ok(development_path())
}

pub(super) fn development_path() -> PathBuf {
    std::env::var_os("SING_BOX_PATH").map_or_else(|| PathBuf::from(INSTALLED_CORE), PathBuf::from)
}

fn bundled_path(executable: &Path) -> PathBuf {
    match executable.parent() {
        Some(dir) if dir != Path::new("/usr/bin") => dir.join("cores/sing-box"),
        _ => PathBuf::from(INSTALLED_CORE),
    }
}

pub(crate) struct Core {
    path: PathBuf,
}

impl Core {
    pub(crate) fn load() -> Result<Self> {
        Self::load_cancellable(&|| false)
    }

    pub(super) fn load_cancellable(cancelled: &dyn Fn() -> bool) -> Result<Self> {
        Self::verified(&configured_path()?, cancelled)
    }

    pub(crate) fn verified(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<Self> {
        let path = path.canonicalize().with_context(|| {
            format!(
                "Failed to locate sing-box at {} (expected {VERSION})",
                path.display()
            )
        })?;
        let display = path.display();
        let output = run_until_exit(
            Command::new(&path).arg("version").stdout(Stdio::piped()),
            cancelled,
            Some(VERSION_TIMEOUT),
        )
        .with_context(|| {
            format!("Failed to read the sing-box version at {display} (expected {VERSION})")
        })?;
        anyhow::ensure!(
            output.status.success(),
            "sing-box version failed at {display} (expected {VERSION}, {}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        verify_version(&path, &String::from_utf8_lossy(&output.stdout))?;
        Ok(Self { path })
    }

    pub(super) fn check_config(&self, path: &Path, cancelled: &dyn Fn() -> bool) -> Result<()> {
        let output = run_until_exit(
            Command::new(&self.path)
                .args(["check", "--disable-color", "-c"])
                .arg(path)
                .stdout(Stdio::null()),
            cancelled,
            None,
        )
        .with_context(|| format!("Failed to run {} check", self.path.display()))?;
        anyhow::ensure!(
            output.status.success(),
            "sing-box config validation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(())
    }

    pub(crate) fn spawn_probe(&self, config: &Path) -> Result<TemporaryChild> {
        self.spawn(config, Stdio::null()).map(TemporaryChild)
    }

    pub(super) fn spawn(&self, config: &Path, stderr: Stdio) -> Result<Child> {
        spawn_singbox(
            Command::new(&self.path)
                .args(["run", "-c"])
                .arg(config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(stderr),
        )
        .with_context(|| format!("Failed to start sing-box (binary: {})", self.path.display()))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

fn verify_version(path: &Path, stdout: &str) -> Result<()> {
    let version = stdout
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("sing-box version "))
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .unwrap_or("unknown");
    anyhow::ensure!(
        version == VERSION,
        "sing-box version mismatch at {}: expected {VERSION}, found {version}",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_bundled_core_in_a_package_or_unpacked_release() {
        assert_eq!(
            bundled_path(Path::new("/usr/bin/kvn")),
            Path::new(INSTALLED_CORE)
        );
        assert_eq!(
            bundled_path(Path::new("/tmp/kvn-release/kvn")),
            Path::new("/tmp/kvn-release/cores/sing-box")
        );
    }

    #[test]
    fn only_the_pinned_release_is_accepted() {
        let path = Path::new("/test/sing-box");
        verify_version(
            path,
            &format!("sing-box version {VERSION}\nEnvironment: linux"),
        )
        .unwrap();
        for other in [
            format!("{VERSION}-beta.1"),
            "99.0.0".into(),
            "1.13.2".into(),
        ] {
            let error = verify_version(path, &format!("sing-box version {other}")).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("expected {VERSION}, found {other}"))
            );
        }
        assert!(verify_version(path, &format!("development build {VERSION}")).is_err());
    }

    #[test]
    fn commands_keep_the_verified_version_when_an_upgrade_retargets_the_link() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("original");
        std::fs::write(
            &binary,
            format!("#!/bin/sh\necho 'sing-box version {VERSION}'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("sing-box");
        symlink(&binary, &link).unwrap();
        let core = Core::verified(&link, &|| false).unwrap();
        std::fs::remove_file(&link).unwrap();
        symlink("/usr/bin/false", &link).unwrap();
        let mut child = core.spawn(Path::new("config.json"), Stdio::null()).unwrap();
        assert!(child.wait().unwrap().success());
        assert!(Core::verified(&link, &|| false).is_err());
    }
}
