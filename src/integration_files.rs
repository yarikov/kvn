use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const KILLSWITCH_HELPER: &str = include_str!("../contrib/killswitch-helper.sh");
pub(crate) const KILLSWITCH_RULESET: &str = include_str!("../contrib/killswitch.nft");
pub(crate) const KILLSWITCH_UNIT: &str = include_str!("../contrib/kvn-killswitch.service");
const KILLSWITCH_SUDOERS: &str = include_str!("../contrib/kvn-killswitch.sudoers");
const COMPAT_SUDOERS: &str = concat!(
    include_str!("../contrib/kvn-killswitch.sudoers"),
    include_str!("../contrib/kvn-killswitch-compat.sudoers"),
);
pub(crate) const POLKIT_RULE: &str = include_str!("../contrib/49-kvn-sing-box.rules");

pub(crate) const KILLSWITCH_HELPER_PATH: &str = "/usr/lib/kvn/killswitch-helper.sh";
const KILLSWITCH_RULESET_PATH: &str = "/etc/kvn/killswitch.nft";
const KILLSWITCH_UNIT_PATH: &str = "/etc/systemd/system/kvn-killswitch.service";
const KILLSWITCH_SUDOERS_PATH: &str = "/etc/sudoers.d/kvn-killswitch";
const LEGACY_POLKIT_RULE_PATH: &str = "/etc/polkit-1/rules.d/49-kvn-tui.rules";
const LEGACY_HELPER_PATH: &str = "/usr/lib/kvn-tui/killswitch-helper.sh";
const POLKIT_RULE_PATH: &str = "/etc/polkit-1/rules.d/49-kvn-sing-box.rules";
const KILLSWITCH_SUDOERS_STAMP_PATH: &str = "/var/lib/kvn/integrations/killswitch-sudoers.sha256";
const POLKIT_STAMP_PATH: &str = "/var/lib/kvn/integrations/polkit.sha256";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StampState {
    Current,
    Outdated,
    Missing,
}

pub(crate) fn under_root(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

pub(crate) fn killswitch_sudoers(root: &Path) -> &'static str {
    if under_root(root, LEGACY_HELPER_PATH)
        .symlink_metadata()
        .is_ok()
    {
        COMPAT_SUDOERS
    } else {
        KILLSWITCH_SUDOERS
    }
}

pub(crate) fn outdated_killswitch_files(root: &Path) -> Vec<&'static str> {
    let readable = [
        (
            "killswitch-helper.sh",
            KILLSWITCH_HELPER_PATH,
            KILLSWITCH_HELPER,
        ),
        (
            "killswitch.nft",
            KILLSWITCH_RULESET_PATH,
            KILLSWITCH_RULESET,
        ),
        (
            "kvn-killswitch.service",
            KILLSWITCH_UNIT_PATH,
            KILLSWITCH_UNIT,
        ),
    ];
    let mut outdated: Vec<&'static str> = readable
        .into_iter()
        .filter(|(_, path, expected)| !installed_matches(&under_root(root, path), expected))
        .map(|(name, _, _)| name)
        .collect();
    if stamp_state(
        root,
        KILLSWITCH_SUDOERS_STAMP_PATH,
        killswitch_sudoers(root),
    ) != StampState::Current
    {
        outdated.push("sudoers rule");
    }
    if legacy_killswitch_installed(root) {
        outdated.push("legacy kill switch files");
    }
    outdated
}

pub(crate) fn polkit_rule_state(root: &Path) -> StampState {
    if legacy_polkit_installed(root) {
        return StampState::Outdated;
    }
    stamp_state(root, POLKIT_STAMP_PATH, POLKIT_RULE)
}

fn killswitch_files(root: &Path) -> [(&'static str, &'static str); 4] {
    [
        (KILLSWITCH_HELPER_PATH, KILLSWITCH_HELPER),
        (KILLSWITCH_RULESET_PATH, KILLSWITCH_RULESET),
        (KILLSWITCH_UNIT_PATH, KILLSWITCH_UNIT),
        (KILLSWITCH_SUDOERS_PATH, killswitch_sudoers(root)),
    ]
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Migration {
    pub polkit: bool,
    pub killswitch: bool,
}

pub(crate) fn pending_migration(
    root: &Path,
    polkit: bool,
    killswitch: bool,
    setup: bool,
) -> Option<Migration> {
    let migration = Migration {
        polkit: legacy_polkit_installed(root) && !polkit_rule_grants_legacy_group(root),
        killswitch: legacy_killswitch_installed(root),
    };
    ((migration.polkit && (polkit || setup)) || (migration.killswitch && (killswitch || setup)))
        .then_some(migration)
}

pub(crate) fn legacy_killswitch_installed(root: &Path) -> bool {
    let helper = under_root(root, LEGACY_HELPER_PATH);
    (helper.symlink_metadata().is_ok()
        && helper.read_link().as_deref().ok() != Some(Path::new("../kvn/killswitch-helper.sh")))
        || [
            "/etc/kvn-tui/killswitch.nft",
            "/etc/systemd/system/kvn-tui-killswitch.service",
            "/etc/sudoers.d/kvn-tui-killswitch",
        ]
        .iter()
        .any(|path| under_root(root, path).exists())
}

fn legacy_polkit_installed(root: &Path) -> bool {
    under_root(root, LEGACY_POLKIT_RULE_PATH).exists()
}

pub(crate) fn killswitch_installed(root: &Path) -> bool {
    killswitch_files(root)
        .iter()
        .any(|(path, _)| under_root(root, path).exists())
}

pub(crate) fn killswitch_outdated(root: &Path) -> bool {
    killswitch_files(root)
        .iter()
        .any(|(path, expected)| !installed_matches(&under_root(root, path), expected))
        || stamp_state(
            root,
            KILLSWITCH_SUDOERS_STAMP_PATH,
            killswitch_sudoers(root),
        ) != StampState::Current
}

pub(crate) fn polkit_rule_installed(root: &Path) -> bool {
    under_root(root, POLKIT_RULE_PATH).exists()
}

pub(crate) fn polkit_rule_grants_legacy_group(root: &Path) -> bool {
    [LEGACY_POLKIT_RULE_PATH, POLKIT_RULE_PATH]
        .iter()
        .any(|path| {
            fs::read_to_string(under_root(root, path))
                .is_ok_and(|rule| rule.contains("subject.isInGroup(\"network\")"))
        })
}

pub(crate) fn polkit_rule_outdated(root: &Path) -> bool {
    !installed_matches(&under_root(root, POLKIT_RULE_PATH), POLKIT_RULE)
        || polkit_rule_state(root) != StampState::Current
}

fn installed_matches(path: &Path, expected: &str) -> bool {
    fs::read_to_string(path).is_ok_and(|installed| installed.trim_end() == expected.trim_end())
}

fn stamp_state(root: &Path, stamp: &str, expected: &str) -> StampState {
    match fs::read_to_string(under_root(root, stamp)) {
        Ok(recorded) if recorded.trim() == sha256_hex(expected.as_bytes()) => StampState::Current,
        Ok(_) => StampState::Outdated,
        Err(_) => StampState::Missing,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
pub(crate) fn install_current(root: &Path) {
    for (path, contents) in [
        (KILLSWITCH_HELPER_PATH, KILLSWITCH_HELPER.to_owned()),
        (KILLSWITCH_RULESET_PATH, KILLSWITCH_RULESET.to_owned()),
        (KILLSWITCH_UNIT_PATH, KILLSWITCH_UNIT.to_owned()),
        (KILLSWITCH_SUDOERS_PATH, KILLSWITCH_SUDOERS.to_owned()),
        (POLKIT_RULE_PATH, POLKIT_RULE.to_owned()),
        (
            KILLSWITCH_SUDOERS_STAMP_PATH,
            format!("{}\n", sha256_hex(KILLSWITCH_SUDOERS.as_bytes())),
        ),
        (
            POLKIT_STAMP_PATH,
            format!("{}\n", sha256_hex(POLKIT_RULE.as_bytes())),
        ),
    ] {
        let path = under_root(root, path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn current_installation_has_no_outdated_files() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        assert!(outdated_killswitch_files(root.path()).is_empty());
        assert_eq!(polkit_rule_state(root.path()), StampState::Current);
    }

    #[test]
    fn helper_with_extra_trailing_newline_is_current() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        fs::write(
            under_root(root.path(), KILLSWITCH_HELPER_PATH),
            format!("{KILLSWITCH_HELPER}\n"),
        )
        .unwrap();
        assert!(outdated_killswitch_files(root.path()).is_empty());
    }

    #[test]
    fn changed_and_missing_files_are_reported() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        fs::write(
            under_root(root.path(), KILLSWITCH_RULESET_PATH),
            "table inet kvn_killswitch {}\n",
        )
        .unwrap();
        fs::write(
            under_root(root.path(), KILLSWITCH_SUDOERS_STAMP_PATH),
            sha256_hex(b"%network ALL=(root) NOPASSWD: /usr/lib/kvn/killswitch-helper.sh\n"),
        )
        .unwrap();
        fs::remove_file(under_root(root.path(), KILLSWITCH_UNIT_PATH)).unwrap();
        assert_eq!(
            outdated_killswitch_files(root.path()),
            ["killswitch.nft", "kvn-killswitch.service", "sudoers rule"]
        );
    }

    #[test]
    fn missing_sudoers_stamp_is_outdated() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        fs::remove_file(under_root(root.path(), KILLSWITCH_SUDOERS_STAMP_PATH)).unwrap();
        assert_eq!(outdated_killswitch_files(root.path()), ["sudoers rule"]);
    }

    #[test]
    fn polkit_stamp_states() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(polkit_rule_state(root.path()), StampState::Missing);
        install_current(root.path());
        fs::write(under_root(root.path(), POLKIT_STAMP_PATH), "0".repeat(64)).unwrap();
        assert_eq!(polkit_rule_state(root.path()), StampState::Outdated);
    }

    #[test]
    fn payloads_grant_only_their_own_group() {
        for rules in [KILLSWITCH_SUDOERS, COMPAT_SUDOERS] {
            assert!(rules.contains("%kvn-killswitch ALL=(root) NOPASSWD:"));
            assert!(!rules.contains("%kvn-sing-box"));
        }
        assert!(!POLKIT_RULE.contains("kvn-killswitch"));
        assert!(!KILLSWITCH_SUDOERS.contains("%network"));
        for action in [
            "org.freedesktop.resolve1.set-dns-servers",
            "org.freedesktop.resolve1.set-domains",
            "org.freedesktop.resolve1.set-default-route",
            "org.freedesktop.resolve1.set-dns-over-tls",
            "org.freedesktop.resolve1.revert",
            "org.freedesktop.resolve1.flush-caches",
        ] {
            assert!(POLKIT_RULE.contains(action));
        }
        assert!(POLKIT_RULE.contains("subject.isInGroup(\"kvn-sing-box\")"));
        assert!(!POLKIT_RULE.contains("org.freedesktop.NetworkManager"));
        assert!(!POLKIT_RULE.contains("subject.isInGroup(\"network\")"));
    }

    #[test]
    fn nothing_is_installed_in_an_empty_root() {
        let root = tempfile::tempdir().unwrap();
        assert!(!killswitch_installed(root.path()));
        assert!(!polkit_rule_installed(root.path()));
    }

    #[test]
    fn migration_coordinates_only_installed_integrations_sharing_the_group() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let rule = under_root(root, LEGACY_POLKIT_RULE_PATH);
        fs::create_dir_all(rule.parent().unwrap()).unwrap();
        fs::write(&rule, "old rule").unwrap();
        assert_eq!(pending_migration(root, false, true, false), None);
        assert_eq!(
            pending_migration(root, true, true, false),
            Some(Migration {
                polkit: true,
                killswitch: false
            })
        );
        let unit = under_root(root, "/etc/systemd/system/kvn-tui-killswitch.service");
        fs::create_dir_all(unit.parent().unwrap()).unwrap();
        fs::write(unit, "old unit").unwrap();
        assert_eq!(
            pending_migration(root, false, true, false),
            Some(Migration {
                polkit: true,
                killswitch: true
            })
        );
        fs::write(rule, r#"subject.isInGroup("network")"#).unwrap();
        assert_eq!(
            pending_migration(root, true, true, false),
            Some(Migration {
                polkit: false,
                killswitch: true
            })
        );
        assert_eq!(pending_migration(root, true, false, false), None);
        assert!(pending_migration(root, true, false, true).is_some());
    }

    #[test]
    fn compatibility_link_alone_does_not_repeat_the_migration() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        let helper = under_root(root.path(), LEGACY_HELPER_PATH);
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        assert!(!killswitch_sudoers(root.path()).contains(LEGACY_HELPER_PATH));
        std::os::unix::fs::symlink("../kvn/killswitch-helper.sh", &helper).unwrap();
        assert!(killswitch_sudoers(root.path()).contains(LEGACY_HELPER_PATH));
        assert_eq!(pending_migration(root.path(), true, true, false), None);
        fs::remove_file(&helper).unwrap();
        fs::write(helper, "old helper").unwrap();
        assert!(legacy_killswitch_installed(root.path()));
    }

    #[test]
    fn current_installation_is_installed_and_not_outdated() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        assert!(killswitch_installed(root.path()));
        assert!(polkit_rule_installed(root.path()));
        assert!(!killswitch_outdated(root.path()));
        assert!(!polkit_rule_outdated(root.path()));
    }

    #[test]
    fn changed_file_outdates_only_its_integration() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        fs::write(
            under_root(root.path(), POLKIT_RULE_PATH),
            "polkit.addRule(old);\n",
        )
        .unwrap();
        assert!(polkit_rule_outdated(root.path()));
        assert!(!killswitch_outdated(root.path()));

        install_current(root.path());
        fs::write(
            under_root(root.path(), KILLSWITCH_SUDOERS_PATH),
            "changed sudoers rule",
        )
        .unwrap();
        assert!(killswitch_outdated(root.path()));
        assert!(!polkit_rule_outdated(root.path()));
    }

    #[test]
    fn installation_without_stamps_is_outdated() {
        let root = tempfile::tempdir().unwrap();
        install_current(root.path());
        fs::remove_file(under_root(root.path(), POLKIT_STAMP_PATH)).unwrap();
        fs::remove_file(under_root(root.path(), KILLSWITCH_SUDOERS_STAMP_PATH)).unwrap();
        assert!(polkit_rule_outdated(root.path()));
        assert!(killswitch_outdated(root.path()));
    }

    #[test]
    fn only_a_rule_for_the_network_group_grants_the_legacy_group() {
        let root = tempfile::tempdir().unwrap();
        assert!(!polkit_rule_grants_legacy_group(root.path()));
        install_current(root.path());
        assert!(!polkit_rule_grants_legacy_group(root.path()));
        fs::write(
            under_root(root.path(), POLKIT_RULE_PATH),
            "polkit.addRule(function(action, subject) {\n    if (subject.isInGroup(\"network\")) {\n        return polkit.Result.YES;\n    }\n});\n",
        )
        .unwrap();
        assert!(polkit_rule_grants_legacy_group(root.path()));
    }
}
