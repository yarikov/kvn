pub(crate) mod migration;

use std::path::PathBuf;

pub fn runtime_dir() -> anyhow::Result<PathBuf> {
    Ok(runtime_root()?.join("kvn"))
}

pub(crate) fn runtime_root() -> anyhow::Result<PathBuf> {
    dirs::runtime_dir().ok_or_else(|| {
        anyhow::anyhow!("XDG_RUNTIME_DIR is not set; kvn requires a desktop user session")
    })
}

pub fn ensure_runtime_dir() -> anyhow::Result<PathBuf> {
    ensure_private_runtime_dir(runtime_dir()?)
}

pub(crate) fn daemon_lock_path() -> anyhow::Result<PathBuf> {
    Ok(ensure_runtime_dir()?.join("daemon.lock"))
}

fn ensure_private_runtime_dir(dir: PathBuf) -> anyhow::Result<PathBuf> {
    use anyhow::{Context, ensure};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create runtime directory {:?}", dir))?;
    let metadata = std::fs::symlink_metadata(&dir)
        .with_context(|| format!("Failed to inspect runtime directory {:?}", dir))?;
    ensure!(
        metadata.file_type().is_dir(),
        "Runtime path is not a directory"
    );
    #[allow(unsafe_code)]
    let uid = unsafe { libc::getuid() };
    ensure!(
        metadata.uid() == uid,
        "Runtime directory is not owned by the current user"
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("Failed to protect runtime directory {:?}", dir))?;
    Ok(dir)
}

pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("kvn"))
}

pub(crate) fn legacy_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("kvn-tui"))
}

pub fn routing_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("routing.json"))
}

pub fn state_dir() -> Option<PathBuf> {
    dirs::state_dir().map(|d| d.join("kvn"))
}

pub fn support_prompt_path() -> Option<PathBuf> {
    state_dir().map(|d| d.join("support-prompt.json"))
}

pub fn onboarding_path() -> Option<PathBuf> {
    state_dir().map(|d| d.join("onboarding.json"))
}

const SINGBOX_CACHE: &str = "sing-box-cache.db";

pub fn singbox_cache_path() -> Option<PathBuf> {
    state_dir().map(|d| d.join(SINGBOX_CACHE))
}

pub fn profiles_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("profiles.json"))
}

pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

pub fn singbox_log_path() -> PathBuf {
    state_dir()
        .map(|d| d.join("logs/sing-box.log"))
        .unwrap_or_else(|| PathBuf::from("sing-box.log"))
}

pub fn app_log_path() -> PathBuf {
    state_dir()
        .map(|d| d.join("logs/app.log"))
        .unwrap_or_else(|| PathBuf::from("app.log"))
}

pub fn temp_singbox_config_path() -> anyhow::Result<PathBuf> {
    Ok(runtime_dir()?.join("sing-box.json"))
}

pub fn temp_test_config_path(id: &uuid::Uuid) -> anyhow::Result<PathBuf> {
    Ok(runtime_dir()?.join(format!("test-{id}.json")))
}

pub fn geo_dir() -> PathBuf {
    state_dir()
        .map(|d| d.join("geo"))
        .unwrap_or_else(|| PathBuf::from("./geo"))
}

const STATE_JSON: &str = "state.json";

pub(crate) fn state_json_path() -> anyhow::Result<PathBuf> {
    Ok(runtime_dir()?.join(STATE_JSON))
}

pub(crate) fn ensure_state_json_path() -> anyhow::Result<PathBuf> {
    Ok(ensure_runtime_dir()?.join(STATE_JSON))
}

pub(crate) fn legacy_state_json_path() -> Option<PathBuf> {
    legacy_config_dir().map(|dir| dir.join(STATE_JSON))
}

pub fn ensure_config_dirs() -> anyhow::Result<PathBuf> {
    use anyhow::Context;
    use std::fs;

    let dir = config_dir().context("Failed to determine config directory")?;
    fs::create_dir_all(&dir)?;
    let state = state_dir().context("Failed to determine state directory")?;
    fs::create_dir_all(state.join("logs"))?;
    fs::create_dir_all(state.join("geo"))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn singbox_log_path_is_not_empty() {
        let path = singbox_log_path();
        assert!(!path.as_os_str().is_empty());
    }

    #[test]
    fn app_log_path_is_not_empty_and_in_state_dir() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let path = app_log_path();
        assert!(!path.as_os_str().is_empty());
        assert!(path.starts_with(state_dir().unwrap()));
    }

    #[test]
    fn temp_singbox_config_uses_the_sing_box_filename() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", root.path());
        let path = temp_singbox_config_path().unwrap();
        assert_eq!(path, root.path().join("kvn/sing-box.json"));
    }

    #[test]
    fn runtime_directory_requires_xdg_runtime_dir() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::remove("XDG_RUNTIME_DIR");

        let error = runtime_dir().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("requires a desktop user session")
        );
    }

    #[test]
    fn runtime_directory_is_private() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", root.path());
        let expected = root.path().join("kvn");
        std::fs::create_dir(&expected).unwrap();
        std::fs::set_permissions(&expected, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = ensure_runtime_dir().unwrap();

        assert_eq!(dir, expected);
        assert_eq!(
            std::fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn runtime_directory_rejects_symlink() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", root.path());
        std::os::unix::fs::symlink(target.path(), root.path().join("kvn")).unwrap();

        assert!(ensure_runtime_dir().is_err());
    }

    #[test]
    fn geo_dir_is_not_empty() {
        let path = geo_dir();
        assert!(!path.as_os_str().is_empty());
    }

    #[test]
    fn profiles_path_inside_config_dir() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let config = config_dir().unwrap();
        let profiles = profiles_path().unwrap();
        assert!(profiles.starts_with(&config));
    }

    #[test]
    fn state_json_lives_in_the_kvn_runtime_directory() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", root.path());

        assert_eq!(
            state_json_path().unwrap(),
            root.path().join("kvn").join("state.json")
        );
    }

    #[test]
    fn support_prompt_path_uses_kvn_state_directory() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let _state = crate::test_helpers::EnvVarGuard::set("XDG_STATE_HOME", root.path());

        assert_eq!(
            support_prompt_path().unwrap(),
            root.path().join("kvn/support-prompt.json")
        );
    }
}
