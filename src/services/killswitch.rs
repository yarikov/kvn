use super::integration_groups::{GroupStatus, IntegrationGroups};
use anyhow::{Context, Result, bail};
use std::process::Command;

const HELPER: &str = crate::integration_files::KILLSWITCH_HELPER_PATH;
const UNIT: &str = "kvn-killswitch.service";

fn helper_present() -> bool {
    std::path::Path::new(HELPER).is_file()
}

fn run_helper(args: &[&str]) -> Result<()> {
    if !helper_present() {
        bail!(
            "kill switch helper not installed at {} — run `sudo kvn setup --killswitch`",
            HELPER
        );
    }
    let output = Command::new("sudo")
        .arg("-n")
        .arg(HELPER)
        .args(args)
        .output()
        .with_context(|| format!("failed to spawn sudo {}", HELPER))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "{} {:?} failed ({}): {}{}",
            HELPER,
            args,
            output.status,
            stderr.trim(),
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!(" / {}", stdout.trim())
            }
        );
    }
    Ok(())
}

pub fn apply(enabled: bool) -> Result<()> {
    if crate::integration_files::legacy_killswitch_installed(std::path::Path::new("/")) {
        bail!(
            "kill switch migration is incomplete; run `sudo kvn refresh --killswitch --polkit --if-outdated`"
        );
    }
    if enabled && helper_present() {
        ensure_integration_group_ready(IntegrationGroups::probe().kill_switch)?;
    }
    if !enabled && !helper_present() && !helper_needed_to_disable(is_active().ok()) {
        return Ok(());
    }
    run_helper(&[if enabled { "enable" } else { "disable" }])
}

fn helper_needed_to_disable(active: Option<bool>) -> bool {
    active != Some(false)
}

fn ensure_integration_group_ready(status: Option<GroupStatus>) -> Result<()> {
    match status {
        Some(GroupStatus::PendingActivation) => {
            bail!("reboot to activate the `kvn-killswitch` group")
        }
        Some(GroupStatus::NotMember) => bail!(
            "the current user is not in the `kvn-killswitch` group; run `sudo kvn setup --killswitch`, then reboot"
        ),
        Some(GroupStatus::Active) | None => Ok(()),
    }
}

pub fn is_active() -> Result<bool> {
    let output = Command::new("systemctl")
        .arg("is-active")
        .arg("--quiet")
        .args([UNIT, "kvn-tui-killswitch.service"])
        .output()
        .context("failed to spawn systemctl")?;
    classify_active_exit_code(output.status.code()).with_context(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!(
            "failed to query {} state ({}): {}",
            UNIT,
            output.status,
            stderr.trim()
        )
    })
}

fn classify_active_exit_code(code: Option<i32>) -> Result<bool> {
    match code {
        Some(0) => Ok(true),
        Some(3 | 4) => Ok(false),
        Some(code) => bail!("systemctl is-active exited with code {code}"),
        None => bail!("systemctl is-active terminated by signal"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GroupStatus, classify_active_exit_code, ensure_integration_group_ready,
        helper_needed_to_disable,
    };

    #[test]
    fn disabling_an_inactive_unit_does_not_need_the_helper() {
        assert!(!helper_needed_to_disable(Some(false)));
        assert!(helper_needed_to_disable(Some(true)));
        assert!(helper_needed_to_disable(None));
    }

    #[test]
    fn active_exit_code_distinguishes_inactive_from_errors() {
        assert!(classify_active_exit_code(Some(0)).unwrap());
        assert!(!classify_active_exit_code(Some(3)).unwrap());
        assert!(classify_active_exit_code(Some(1)).is_err());
        assert!(!classify_active_exit_code(Some(4)).unwrap());
        assert!(classify_active_exit_code(None).is_err());
    }

    #[test]
    fn inactive_integration_group_has_actionable_error() {
        assert!(ensure_integration_group_ready(Some(GroupStatus::Active)).is_ok());
        assert!(ensure_integration_group_ready(None).is_ok());

        let pending = ensure_integration_group_ready(Some(GroupStatus::PendingActivation))
            .unwrap_err()
            .to_string();
        assert_eq!(pending, "reboot to activate the `kvn-killswitch` group");

        let missing = ensure_integration_group_ready(Some(GroupStatus::NotMember))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("not in the `kvn-killswitch` group"));
        assert!(missing.contains("sudo kvn setup --killswitch"));
    }
}
