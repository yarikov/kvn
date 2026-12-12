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
        hypr.join("bindings.lua.bak.before-kvn-tui.20261212090000"),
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
