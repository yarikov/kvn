use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupStatus {
    Active,
    PendingActivation,
    NotMember,
}

#[derive(Default)]
pub(crate) struct IntegrationGroups {
    pub polkit: Option<GroupStatus>,
    pub kill_switch: Option<GroupStatus>,
}

impl IntegrationGroups {
    pub fn probe() -> Self {
        let Some(active) = id_output(&["-Gn"]) else {
            return Self::default();
        };
        let groups = Self::from_lists(&active, None);
        if groups.polkit.is_some() && groups.kill_switch.is_some() {
            return groups;
        }
        let configured = id_output(&["-un"]).and_then(|name| id_output(&["-Gn", name.trim()]));
        Self::from_lists(&active, configured.as_deref())
    }

    fn from_lists(active: &str, configured: Option<&str>) -> Self {
        let membership = |name| {
            if active.split_whitespace().any(|group| group == name) {
                Some(GroupStatus::Active)
            } else if configured?.split_whitespace().any(|group| group == name) {
                Some(GroupStatus::PendingActivation)
            } else {
                Some(GroupStatus::NotMember)
            }
        };
        Self {
            polkit: membership("kvn-sing-box"),
            kill_switch: membership("kvn-killswitch"),
        }
    }
}

fn id_output(args: &[&str]) -> Option<String> {
    let output = Command::new("id").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{GroupStatus::*, IntegrationGroups};

    #[test]
    fn each_group_has_its_own_session_and_configured_membership() {
        let groups = IntegrationGroups::from_lists(
            "users kvn-sing-box",
            Some("kvn-sing-box kvn-killswitch"),
        );
        assert_eq!(groups.polkit, Some(Active));
        assert_eq!(groups.kill_switch, Some(PendingActivation));
        let groups = IntegrationGroups::from_lists("kvn-killswitch", Some("kvn-sing-box-old"));
        assert_eq!(groups.polkit, Some(NotMember));
        assert_eq!(groups.kill_switch, Some(Active));
        let groups = IntegrationGroups::from_lists("kvn-sing-box kvn-killswitch-old", None);
        assert_eq!(groups.polkit, Some(Active));
        assert_eq!(groups.kill_switch, None);
    }
}
