use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Command, Output};

const LEGACY_WARNING: &str = "Warning: `kvn-tui` is a legacy command and will be removed in a future release.\nUse `kvn` instead.\n\n";

fn invoke_through_symlink(name: &str, argument: &str) -> Output {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join(name);
    symlink(env!("CARGO_BIN_EXE_kvn"), &executable).unwrap();
    Command::new(&executable).arg(argument).output().unwrap()
}

#[test]
fn help_is_identical_except_for_the_legacy_stderr_warning() {
    let canonical = invoke_through_symlink("kvn", "--help");
    let legacy = invoke_through_symlink("kvn-tui", "--help");

    assert!(canonical.status.success());
    assert_eq!(canonical.status, legacy.status);
    assert_eq!(canonical.stdout, legacy.stdout);
    assert!(canonical.stderr.is_empty());
    assert_eq!(String::from_utf8(legacy.stderr).unwrap(), LEGACY_WARNING);
    assert!(
        String::from_utf8(canonical.stdout)
            .unwrap()
            .contains("Usage: kvn")
    );
}

#[test]
fn version_is_identical_except_for_the_legacy_stderr_warning() {
    let canonical = invoke_through_symlink("kvn", "--version");
    let legacy = invoke_through_symlink("kvn-tui", "--version");

    assert!(canonical.status.success());
    assert_eq!(canonical.status, legacy.status);
    assert_eq!(canonical.stdout, legacy.stdout);
    assert_eq!(
        String::from_utf8(canonical.stdout).unwrap(),
        format!("kvn {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(canonical.stderr.is_empty());
    assert_eq!(String::from_utf8(legacy.stderr).unwrap(), LEGACY_WARNING);
}

#[test]
fn clean_omarchy_keeps_backups_in_read_only_directories() {
    let home = tempfile::tempdir().unwrap();
    let hypr = home.path().join(".config/hypr");
    let omarchy = home.path().join(".config/omarchy");
    fs::create_dir_all(&hypr).unwrap();
    fs::create_dir(&omarchy).unwrap();
    fs::write(
        hypr.join("hyprland.lua"),
        "-- kvn-tui window rule: begin\nold rule\n-- kvn-tui window rule: end\n",
    )
    .unwrap();
    let protected_backups = [
        hypr.join("hyprland.lua.bak.before-kvn-tui"),
        hypr.join("bindings.lua.bak.before-kvn.20261212090000"),
    ];
    let writable_backup = omarchy.join("shell.json.bak.before-kvn-tui");
    for backup in protected_backups.iter().chain([&writable_backup]) {
        fs::write(backup, "backup").unwrap();
    }

    fs::set_permissions(&hypr, fs::Permissions::from_mode(0o555)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_kvn"))
        .args(["clean", "--omarchy"])
        .env("HOME", home.path())
        .output();
    fs::set_permissions(&hypr, fs::Permissions::from_mode(0o755)).unwrap();
    let output = output.unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    let warning = format!("keeping kvn Omarchy backups in {}", hypr.display());
    assert_eq!(stderr.matches(&warning).count(), 1, "{stderr}");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Kept 2 kvn Omarchy backup file(s).")
    );
    assert!(protected_backups.iter().all(|backup| backup.is_file()));
    assert!(!writable_backup.exists());
}

#[test]
fn offline_edits_do_not_create_competing_config_before_migration() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let old = config.join("kvn-tui");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("profiles.json"), "original").unwrap();
    for args in [
        ["config", "reset", "--profiles", "--yes"],
        ["config", "recover", "--profiles", "backup.json"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kvn"))
            .args(args)
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_RUNTIME_DIR", root.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("migrate"));
    }
    assert!(!config.join("kvn").exists());
}

#[test]
fn daemon_refuses_a_conflict_before_creating_logs_or_loading_defaults() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let state = root.path().join("state");
    let old = config.join("kvn-tui");
    let new = config.join("kvn");
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::write(old.join("profiles.json"), "original").unwrap();
    fs::write(new.join("profiles.json"), "edited").unwrap();
    let output = Command::new("/usr/bin/timeout")
        .args(["5", env!("CARGO_BIN_EXE_kvn"), "--daemon"])
        .env("XDG_CONFIG_HOME", config)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_RUNTIME_DIR", root.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Migration conflict"));
    assert!(!state.exists());
    assert!(!new.join("settings.json").exists());
    assert_eq!(
        fs::read_to_string(old.join("profiles.json")).unwrap(),
        "original"
    );
    assert_eq!(
        fs::read_to_string(new.join("profiles.json")).unwrap(),
        "edited"
    );
}
