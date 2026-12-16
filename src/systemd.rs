use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub(crate) const DAEMON_UNIT: &str = "kvn.service";
const LEGACY_UNIT: &str = "kvn-tui.service";
const USER_UNITS: &str = "/usr/lib/systemd/user";

pub(crate) fn autostart_wants_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("systemd/user/default.target.wants"))
}

pub(crate) fn migrate_autostart(wants: &Path) -> Result<()> {
    let units = Path::new(USER_UNITS);
    if !units.join(DAEMON_UNIT).is_file() {
        return Ok(());
    }
    migrate_link(wants)
}

fn migrate_link(wants: &Path) -> Result<()> {
    let units = Path::new(USER_UNITS);
    let old = wants.join(LEGACY_UNIT);
    match fs::read_link(&old) {
        Ok(target) if target == units.join(LEGACY_UNIT) => {}
        Ok(_) => return Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}", old.display()));
        }
    }
    let current = wants.join(DAEMON_UNIT);
    let target = units.join(DAEMON_UNIT);
    match symlink(&target, &current) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                fs::read_link(&current)? == target,
                "Conflicting autostart link {}",
                current.display()
            );
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot create {}", current.display()));
        }
    }
    fs::remove_file(&old).with_context(|| format!("Cannot remove {}", old.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_package_autostart_is_migrated() {
        let dir = tempfile::tempdir().unwrap();
        let wants = dir.path();
        let old = wants.join(LEGACY_UNIT);
        let new = wants.join(DAEMON_UNIT);
        migrate_link(wants).unwrap();
        assert!(!new.is_symlink());
        symlink("/custom/kvn-tui.service", &old).unwrap();
        migrate_link(wants).unwrap();
        assert!(!new.is_symlink());
        fs::remove_file(&old).unwrap();
        symlink("/usr/lib/systemd/user/kvn-tui.service", &old).unwrap();
        symlink("/custom/kvn.service", &new).unwrap();
        assert!(migrate_link(wants).is_err());
        assert!(old.is_symlink());
        assert_eq!(
            fs::read_link(&new).unwrap(),
            Path::new("/custom/kvn.service")
        );
        fs::remove_file(&new).unwrap();
        migrate_link(wants).unwrap();
        assert!(!old.is_symlink());
        assert_eq!(
            fs::read_link(new).unwrap(),
            Path::new("/usr/lib/systemd/user/kvn.service")
        );
    }
}
