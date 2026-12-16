use std::ffi::CString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub(crate) struct Migration {
    pub(crate) legacy: PathBuf,
    config: PathBuf,
    files: Vec<PathBuf>,
    state_dirs: Vec<PathBuf>,
    linked: bool,
    legacy_state: bool,
}

fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Cannot inspect {}", path.display())),
    }
}

impl Migration {
    pub(crate) fn inspect() -> Result<Option<Self>> {
        let legacy = super::legacy_config_dir().context("Cannot locate legacy configuration")?;
        let config = super::config_dir().context("Cannot locate configuration")?;
        Self::inspect_at(legacy, config)
    }

    fn inspect_at(legacy: PathBuf, config: PathBuf) -> Result<Option<Self>> {
        if !present(&legacy)? {
            return Ok(None);
        }
        let linked = legacy.is_symlink();
        ensure!(
            legacy.is_dir(),
            "Expected a directory at {}",
            legacy.display()
        );
        if present(&config)? {
            ensure!(
                !linked && config.symlink_metadata()?.is_dir(),
                "Migration conflict between {} and {}. Cannot merge these paths safely. Move one aside before starting kvn.",
                legacy.display(),
                config.display()
            );
        }
        let mut legacy_state = false;
        let mut files = Vec::new();
        let mut state_dirs = Vec::new();
        for entry in
            fs::read_dir(&legacy).with_context(|| format!("Cannot read {}", legacy.display()))?
        {
            let entry = entry?;
            let name = entry.file_name();
            if name == "logs" || name == "geo" {
                state_dirs.push(entry.path());
                continue;
            }
            if name == super::STATE_JSON
                && crate::services::waybar::legacy_state_at(&entry.path()).is_some()
            {
                legacy_state = true;
                continue;
            }
            let target = config.join(name);
            ensure!(
                !present(&target)?,
                "Migration conflict between {} and {}. Back up both copies and move one aside before starting kvn.",
                entry.path().display(),
                target.display()
            );
            files.push(entry.path());
        }
        Ok(Some(Self {
            legacy,
            config,
            files,
            state_dirs,
            linked,
            legacy_state,
        }))
    }

    pub(crate) fn has_config(&self) -> bool {
        self.linked || !self.files.is_empty()
    }

    pub(crate) fn apply(self, state: &Path) -> Result<Vec<anyhow::Error>> {
        let mut warnings = Vec::new();
        ensure!(
            self.legacy.is_symlink() == self.linked,
            "Legacy configuration changed during migration"
        );
        let mode = self.legacy.metadata()?.permissions().mode();
        self.make_internal_config_links_relative()?;
        if self.legacy_state {
            self.migrate_legacy_state()?;
        }
        if state == self.config && !present(&self.config)? {
            move_once(&self.legacy, &self.config)?;
            return Ok(warnings);
        }
        if !self.state_dirs.is_empty() {
            fs::create_dir_all(state)?;
        }
        for source in &self.state_dirs {
            if let Err(error) = self.merge_state_dir(source, state, mode) {
                warnings.push(error);
            }
        }
        if self.linked || (warnings.is_empty() && !present(&self.config)?) {
            move_once(&self.legacy, &self.config)?;
        } else {
            if !self.files.is_empty() {
                prepare_directory(&self.config, mode)?;
            }
            for source in self.files {
                move_once(&source, &self.config.join(source.file_name().unwrap()))?;
            }
            if warnings.is_empty() {
                fs::remove_dir(&self.legacy)
                    .with_context(|| format!("Cannot remove {}", self.legacy.display()))?;
            }
        }
        Ok(warnings)
    }

    fn make_internal_config_links_relative(&self) -> Result<()> {
        for path in &self.files {
            if !path.is_symlink() {
                continue;
            }
            let target = path.read_link()?;
            let Ok(relative) = target.strip_prefix(&self.legacy) else {
                continue;
            };
            if relative
                .components()
                .any(|part| part == std::path::Component::ParentDir)
                || !self.files.iter().any(|entry| target.starts_with(entry))
            {
                continue;
            }
            let link = tempfile::Builder::new().make_in(&self.legacy, |temp| {
                std::os::unix::fs::symlink(relative, temp)
            })?;
            ensure!(
                path.read_link()? == target,
                "Configuration link changed during migration: {}",
                path.display()
            );
            link.persist(path)
                .map_err(|error| error.error)
                .with_context(|| format!("Cannot update configuration link {}", path.display()))?;
            fs::File::open(&self.legacy)?.sync_all()?;
        }
        Ok(())
    }

    fn merge_state_dir(&self, source: &Path, state: &Path, parent_mode: u32) -> Result<()> {
        let target = state.join(source.file_name().unwrap());
        let metadata = source.symlink_metadata()?;
        ensure!(
            metadata.is_dir(),
            "Expected a directory at {}",
            source.display()
        );
        let mode = metadata.permissions().mode() & parent_mode;
        prepare_directory(&target, mode)?;
        let mut failures = Vec::new();
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let path = entry.path();
            let dest = target.join(entry.file_name());
            let result = if path.is_symlink() {
                self.transfer_state_link(&path, &dest, state)
            } else {
                transfer_state_file(&path, &dest, self.linked)
            };
            if let Err(error) = result {
                failures.push(format!("{error:#}"));
            }
        }
        ensure!(failures.is_empty(), "{}", failures.join(", "));
        if !self.linked {
            fs::remove_dir(source)?;
        }
        Ok(())
    }

    fn transfer_state_link(&self, source: &Path, target: &Path, state: &Path) -> Result<()> {
        let link = source.read_link()?;
        let destination = match link
            .strip_prefix("..")
            .or_else(|_| link.strip_prefix(&self.legacy))
        {
            Ok(relative) if relative.starts_with("geo") || relative.starts_with("logs") => {
                state.join(relative)
            }
            Ok(relative) => self.config.join(relative),
            Err(_) => link,
        };
        std::os::unix::fs::symlink(destination, target)
            .with_context(|| format!("Cannot create link {}", target.display()))?;
        if !self.linked {
            fs::remove_file(source)?;
        }
        Ok(())
    }

    fn migrate_legacy_state(&self) -> Result<()> {
        let path = self.legacy.join(super::STATE_JSON);
        let state = crate::services::waybar::legacy_state_at(&path)
            .context("Legacy state changed during migration")?;
        let runtime = super::ensure_state_json_path()?;
        if !present(&runtime)? {
            crate::atomic_write::write_if_unchanged(&runtime, &serde_json::to_vec(&state)?, None)?;
        }
        if !self.linked {
            fs::remove_file(&path)?;
        }
        Ok(())
    }
}

fn prepare_directory(path: &Path, source_mode: u32) -> Result<()> {
    if !present(path)? {
        fs::DirBuilder::new().mode(0o700).create(path)?;
        return Ok(());
    }
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_dir(),
        "Expected a directory at {}",
        path.display()
    );
    let mode = metadata.permissions().mode();
    let restricted = mode & (source_mode | !0o077);
    if restricted != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(restricted))?;
    }
    Ok(())
}

fn transfer_state_file(source: &Path, target: &Path, keep_source: bool) -> Result<()> {
    if !keep_source {
        match move_once(source, target) {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::CrossesDevices) => {}
            result => return result,
        }
    }
    ensure!(
        source.symlink_metadata()?.is_file(),
        "Expected a regular file at {}",
        source.display()
    );
    let directory = target.parent().context("Missing state file directory")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    std::io::copy(&mut fs::File::open(source)?, &mut file)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(target)
        .with_context(|| format!("Cannot copy {} to {}", source.display(), target.display()))?;
    if !keep_source {
        fs::File::open(directory)?.sync_all()?;
        fs::remove_file(source)?;
    }
    Ok(())
}

pub(crate) fn migrate_singbox_cache(state: &Path) -> Result<()> {
    let legacy = state.join("singbox-cache.db");
    let target = state.join(super::SINGBOX_CACHE);
    if present(&target)? || !present(&legacy)? {
        return Ok(());
    }
    ensure!(
        legacy.symlink_metadata()?.is_file(),
        "Expected a regular file at {}",
        legacy.display()
    );
    move_once(&legacy, &target)
}

fn move_once(source: &Path, target: &Path) -> Result<()> {
    let from = CString::new(source.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    #[allow(unsafe_code)]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Cannot move {} to {}", source.display(), target.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singbox_cache_migrates_independently_of_the_config_directory() {
        let state = tempfile::tempdir().unwrap();
        let old = state.path().join("singbox-cache.db");
        let new = state.path().join("sing-box-cache.db");
        migrate_singbox_cache(state.path()).unwrap();
        assert!(!new.exists());

        fs::write(&old, b"fake-ip map").unwrap();
        migrate_singbox_cache(state.path()).unwrap();
        assert!(!old.exists());
        assert_eq!(fs::read(&new).unwrap(), b"fake-ip map");

        fs::write(&old, b"other map").unwrap();
        migrate_singbox_cache(state.path()).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"other map");
        assert_eq!(fs::read(&new).unwrap(), b"fake-ip map");
    }

    #[test]
    fn migration_splits_state_and_config_and_preserves_existing_files() {
        for existing in [None, Some(""), Some("routing.json")] {
            let root = tempfile::tempdir().unwrap();
            let old = root.path().join("kvn-tui");
            let new = root.path().join("kvn");
            let state = root.path().join("state/kvn");
            for file in [
                "profiles.json",
                "settings.json",
                "recovery/backup",
                "geo/metadata.json",
                "logs/app.log",
            ] {
                let path = old.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, file).unwrap();
            }
            if let Some(file) = existing {
                fs::create_dir(&new).unwrap();
                if !file.is_empty() {
                    fs::write(new.join(file), "personal").unwrap();
                }
            }
            let plan = Migration::inspect_at(old.clone(), new.clone())
                .unwrap()
                .unwrap();
            assert!(plan.apply(&state).unwrap().is_empty());
            for file in ["profiles.json", "settings.json", "recovery/backup"] {
                assert_eq!(fs::read_to_string(new.join(file)).unwrap(), file);
            }
            for file in ["geo/metadata.json", "logs/app.log"] {
                assert_eq!(fs::read_to_string(state.join(file)).unwrap(), file);
            }
            if existing == Some("routing.json") {
                assert_eq!(
                    fs::read_to_string(new.join("routing.json")).unwrap(),
                    "personal"
                );
            }
            assert!(Migration::inspect_at(old, new).unwrap().is_none());
        }
    }

    #[test]
    fn absolute_config_links_follow_their_targets_when_renaming_or_merging() {
        for merge in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let old = root.path().join("kvn-tui");
            let new = root.path().join("kvn");
            fs::create_dir_all(old.join("accounts")).unwrap();
            if merge {
                fs::create_dir(&new).unwrap();
            }
            fs::write(old.join("accounts/work.json"), "work").unwrap();
            let external = root.path().join("kvn-tui-backup.json");
            fs::write(&external, "settings").unwrap();
            for (name, target) in [
                ("profiles.json", old.join("accounts/work.json")),
                ("settings.json", external.clone()),
                ("routing.json", PathBuf::from("accounts/work.json")),
            ] {
                std::os::unix::fs::symlink(target, old.join(name)).unwrap();
            }

            let plan = Migration::inspect_at(old, new.clone()).unwrap().unwrap();
            plan.apply(&root.path().join("state")).unwrap();

            let profiles = new.join("profiles.json");
            assert!(profiles.is_symlink());
            assert_eq!(fs::read_to_string(profiles).unwrap(), "work");
            assert_eq!(new.join("settings.json").read_link().unwrap(), external);
            assert_eq!(
                new.join("routing.json").read_link().unwrap(),
                Path::new("accounts/work.json")
            );
        }
    }

    #[test]
    fn config_stays_private_when_the_destination_already_exists() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        fs::DirBuilder::new().mode(0o700).create(&old).unwrap();
        fs::create_dir(&new).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(old.join("profiles.json"), "private").unwrap();
        Migration::inspect_at(old, new.clone())
            .unwrap()
            .unwrap()
            .apply(root.path())
            .unwrap();
        assert_eq!(new.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn empty_state_directories_accept_the_old_files() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        let state = root.path().join("state");
        for dir in ["geo", "logs"] {
            fs::create_dir_all(old.join(dir)).unwrap();
            fs::create_dir_all(state.join(dir)).unwrap();
            fs::write(old.join(dir).join("file"), dir).unwrap();
        }
        let plan = Migration::inspect_at(old.clone(), new).unwrap().unwrap();
        assert!(plan.apply(&state).unwrap().is_empty());
        assert!(!old.exists());
        for dir in ["geo", "logs"] {
            assert_eq!(
                fs::read_to_string(state.join(dir).join("file")).unwrap(),
                dir
            );
        }
    }

    #[test]
    fn geo_links_still_resolve_after_splitting_config_and_state() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        let state = root.path().join("state");
        fs::create_dir_all(old.join("geo")).unwrap();
        fs::write(old.join("custom.srs"), "external").unwrap();
        fs::write(old.join("geo/rules.srs"), "local").unwrap();
        for (link, target) in [
            ("external.srs", "../custom.srs"),
            ("local.srs", "rules.srs"),
        ] {
            std::os::unix::fs::symlink(target, old.join("geo").join(link)).unwrap();
        }
        let plan = Migration::inspect_at(old, new).unwrap().unwrap();
        assert!(plan.apply(&state).unwrap().is_empty());
        for name in ["external", "local"] {
            let path = state.join("geo").join(format!("{name}.srs"));
            assert!(path.is_symlink());
            assert_eq!(fs::read_to_string(path).unwrap(), name);
        }
    }

    #[test]
    fn migrating_a_config_link_keeps_its_target_and_copies_state() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("kvn-tui");
        let new = root.path().join("kvn");
        let state = root.path().join("state");
        let dotfiles = root.path().join("dotfiles");
        fs::create_dir_all(dotfiles.join("geo")).unwrap();
        fs::write(dotfiles.join("profiles.json"), "profiles").unwrap();
        fs::write(dotfiles.join("geo/region.srs"), "rules").unwrap();
        std::os::unix::fs::symlink("dotfiles", &old).unwrap();
        let plan = Migration::inspect_at(old.clone(), new.clone())
            .unwrap()
            .unwrap();
        assert!(plan.apply(&state).unwrap().is_empty());
        assert!(!old.is_symlink());
        assert_eq!(new.read_link().unwrap(), Path::new("dotfiles"));
        assert_eq!(
            fs::read_to_string(new.join("profiles.json")).unwrap(),
            "profiles"
        );
        assert_eq!(
            fs::read_to_string(state.join("geo/region.srs")).unwrap(),
            "rules"
        );
        assert_eq!(
            fs::read_to_string(dotfiles.join("geo/region.srs")).unwrap(),
            "rules"
        );
    }

    #[test]
    fn a_dangling_config_link_or_an_occupied_destination_blocks_migration() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("kvn-tui");
        let new = root.path().join("kvn");
        std::os::unix::fs::symlink("dotfiles", &old).unwrap();
        assert!(Migration::inspect_at(old.clone(), new.clone()).is_err());
        fs::create_dir(root.path().join("dotfiles")).unwrap();
        fs::create_dir(&new).unwrap();
        assert!(Migration::inspect_at(old, new).is_err());
    }

    #[test]
    fn an_unrelated_state_file_is_preserved_as_user_data() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        fs::create_dir(&old).unwrap();
        let data = r#"{"connected":true,"personal":42}"#;
        fs::write(old.join("state.json"), data).unwrap();
        let plan = Migration::inspect_at(old, new.clone()).unwrap().unwrap();
        plan.apply(root.path()).unwrap();
        assert_eq!(fs::read_to_string(new.join("state.json")).unwrap(), data);
    }

    #[test]
    fn a_late_conflict_cannot_replace_the_new_file() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("profiles.json"), "original").unwrap();
        let plan = Migration::inspect_at(old.clone(), new.clone())
            .unwrap()
            .unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(new.join("profiles.json"), "edited").unwrap();
        assert!(plan.apply(root.path()).is_err());
        assert_eq!(
            fs::read_to_string(old.join("profiles.json")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(new.join("profiles.json")).unwrap(),
            "edited"
        );
    }

    #[test]
    fn state_move_failure_keeps_the_source_and_does_not_block_profiles() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        let state = root.path().join("state");
        fs::create_dir_all(old.join("geo")).unwrap();
        fs::create_dir_all(state.join("geo")).unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(old.join("geo/test.srs"), "old").unwrap();
        fs::write(old.join("geo/other.srs"), "other").unwrap();
        fs::write(state.join("geo/test.srs"), "new").unwrap();
        fs::write(old.join("profiles.json"), "profiles").unwrap();
        let plan = Migration::inspect_at(old.clone(), new.clone())
            .unwrap()
            .unwrap();
        assert_eq!(plan.apply(&state).unwrap().len(), 1);
        assert!(new.join("profiles.json").exists());
        assert_eq!(new.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::read_to_string(state.join("geo/other.srs")).unwrap(),
            "other"
        );
        assert_eq!(fs::read_to_string(old.join("geo/test.srs")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(state.join("geo/test.srs")).unwrap(),
            "new"
        );
        assert!(
            !Migration::inspect_at(old, new)
                .unwrap()
                .unwrap()
                .has_config()
        );
    }
}
