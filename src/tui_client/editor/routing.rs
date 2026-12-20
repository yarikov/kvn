use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use super::{
    EditIssue, EditSession, EditorOutcome, EditorSnapshot, ExternalEditor, conflict_message,
    edit_until_saved, finish_edit, unresolved_conflicts, write_editor_schema,
};
use crate::app::model::{RoutingRulesEdit, RoutingSettingsRow};
use crate::app::msg::{IpcCommand, RoutingEditResult};
use crate::config::json_pointer::JsonIndex;
use crate::config::repair::routing_issue;
use crate::config::routing::{RoutingConfig, RoutingEditBase, routing_json_schema};

struct RoutingEdit {
    selected_mode: Option<String>,
    base: RoutingEditBase,
    json_schema: Option<String>,
}

impl EditSession for RoutingEdit {
    type Document = RoutingConfig;

    fn check(&self, contents: &str, path: &Path) -> Result<RoutingConfig, EditIssue> {
        check_routing_edit(contents, path)
    }

    fn submit(&self, edited: &RoutingConfig) -> Result<RoutingEditResult> {
        let mut client = crate::ipc::IpcClient::connect()?;
        let request = client.send_request(&IpcCommand::ApplyEditedRouting {
            selected_mode: self.selected_mode.clone(),
            base: self.base.clone(),
            edited: Box::new(edited.clone()),
        })?;
        let snapshot = client
            .read_response(request, Duration::from_secs(10))
            .context(
                "Could not confirm whether routing.json was saved; check it before retrying",
            )?;
        snapshot.routing_edit_result.context(
            "The daemon did not return an editor save result; restart kvn before editing again",
        )
    }

    fn rebase(&mut self, current: RoutingConfig, edited: &RoutingConfig) -> String {
        let with_schema = |routing: &RoutingConfig| RoutingConfig {
            json_schema: self.json_schema.clone(),
            ..routing.clone()
        };
        let base = match &self.base {
            RoutingEditBase::Parsed(base) => with_schema(base),
            RoutingEditBase::Raw(_) => with_schema(&current),
        };
        let document = crate::config::merge::resolution::document(
            &base,
            &with_schema(&current),
            &with_schema(edited),
        );
        self.base = RoutingEditBase::Parsed(Box::new(current));
        document
    }
}

pub fn open_routing_editor(
    mode: &str,
    row: RoutingSettingsRow,
    rules_edit: Option<RoutingRulesEdit>,
    editor: &mut ExternalEditor<'_>,
) -> Result<EditorOutcome> {
    let json_schema = write_editor_schema("routing.schema.json", &routing_json_schema());
    let (base, contents, line) = match rules_edit {
        Some(edit) => {
            let contents = snapshot_contents(&edit.edited, json_schema.clone())?;
            let line = row_line(&edit.edited, &contents, mode, row);
            (RoutingEditBase::Parsed(Box::new(edit.base)), contents, line)
        }
        None => {
            let routing_path =
                crate::paths::routing_path().context("Failed to determine routing path")?;
            let on_disk = fs::read_to_string(&routing_path)
                .with_context(|| format!("Failed to read {}", routing_path.display()))?;
            match check_routing_edit(&on_disk, &routing_path) {
                Ok(routing) => {
                    let contents = snapshot_contents(&routing, json_schema.clone())?;
                    let line = row_line(&routing, &contents, mode, row);
                    (RoutingEditBase::Parsed(Box::new(routing)), contents, line)
                }
                Err(issue) => (RoutingEditBase::Raw(on_disk.clone()), on_disk, issue.line),
            }
        }
    };
    let mut session = RoutingEdit {
        base,
        json_schema,
        selected_mode: None,
    };
    edit_routing(editor, &mut session, contents, line)
}

pub fn submit_routing_rules(edit: &RoutingRulesEdit) -> Result<RoutingEditResult> {
    let session = RoutingEdit {
        selected_mode: edit.selected_mode.clone(),
        base: RoutingEditBase::Parsed(Box::new(edit.base.clone())),
        json_schema: None,
    };
    session.submit(&edit.edited)
}

pub fn resolve_routing_rules_conflict(
    edit: RoutingRulesEdit,
    current: RoutingConfig,
    paths: &[String],
    editor: &mut ExternalEditor<'_>,
) -> Result<EditorOutcome> {
    let mut session = RoutingEdit {
        selected_mode: edit.selected_mode.clone(),
        base: RoutingEditBase::Parsed(Box::new(edit.base)),
        json_schema: write_editor_schema("routing.schema.json", &routing_json_schema()),
    };
    if !editor.retry(&format!(
        "routing.json changed on disk after the routing settings were edited. {}",
        conflict_message(paths)
    ))? {
        return Ok(EditorOutcome::Cancelled { recovery: None });
    }
    let document = session.rebase(current, &edit.edited);
    let line = crate::config::merge::resolution::first_marker_line(&document);
    edit_routing(editor, &mut session, document, line)
}

fn edit_routing(
    editor: &mut ExternalEditor<'_>,
    session: &mut RoutingEdit,
    contents: String,
    line: Option<usize>,
) -> Result<EditorOutcome> {
    let path = crate::paths::ensure_runtime_dir()?
        .join(format!("routing-edit-{}.json", std::process::id()));
    crate::atomic_write::write(&path, contents.as_bytes())
        .context("Failed to create editor snapshot")?;
    let snapshot = EditorSnapshot {
        path: path.clone(),
        remove_on_drop: true,
        recovery_kind: crate::config::recovery::RecoveryKind::RoutingInvalidEdit,
    };
    let result = edit_until_saved(&path, session, editor, line, contents.as_bytes());
    finish_edit(snapshot, contents.as_bytes(), result)
}

fn row_line(
    routing: &RoutingConfig,
    contents: &str,
    mode: &str,
    row: RoutingSettingsRow,
) -> Option<usize> {
    routing
        .modes
        .iter()
        .position(|candidate| candidate.id == mode)
        .and_then(|index| JsonIndex::new(contents).nearest_line(&row_pointer(index, row)))
}

fn row_pointer(mode: usize, row: RoutingSettingsRow) -> String {
    match row {
        RoutingSettingsRow::Dns(row) => format!("/modes/{mode}/dns/{}", row.field()),
        RoutingSettingsRow::Mode => format!("/modes/{mode}"),
        RoutingSettingsRow::Rule(rule) => format!("/modes/{mode}/rules/{rule}"),
        RoutingSettingsRow::Final => format!("/modes/{mode}/final"),
    }
}

fn snapshot_contents(routing: &RoutingConfig, json_schema: Option<String>) -> Result<String> {
    let snapshot = RoutingConfig {
        json_schema,
        ..routing.clone()
    };
    Ok(serde_json::to_string_pretty(&snapshot)? + "\n")
}

fn check_routing_edit(contents: &str, path: &Path) -> Result<RoutingConfig, EditIssue> {
    unresolved_conflicts(contents)?;
    crate::config::routing::check_routing(contents)
        .map_err(|problem| routing_issue(contents, path, problem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::routing::ROUTING_SCHEMA_VERSION;

    fn pretty(routing: &RoutingConfig) -> String {
        serde_json::to_string_pretty(routing).unwrap()
    }

    #[test]
    fn a_routing_edit_lists_every_problem_with_its_line() {
        let mut routing = RoutingConfig::default();
        routing.rule_sets.remove("geoip-ru");
        routing.modes[0].final_outbound = crate::config::routing::Outbound::Direct;
        let contents = pretty(&routing);
        let lines: Vec<_> = contents.lines().collect();
        let final_line = lines
            .iter()
            .position(|line| line.contains("\"final\": \"direct\""))
            .unwrap()
            + 1;

        let issue = check_routing_edit(&contents, Path::new("routing.json")).unwrap_err();

        assert_eq!(issue.line, Some(final_line));
        assert!(issue.message.contains("2 problems"), "{}", issue.message);
        assert!(issue.message.contains("geoip-ru"), "{}", issue.message);
    }

    #[test]
    fn a_routing_edit_reports_broken_json_and_a_newer_schema_at_their_lines() {
        let path = Path::new("routing.json");
        assert_eq!(
            check_routing_edit("{\n  broken\n}", path).unwrap_err().line,
            Some(2)
        );

        let mut document = serde_json::to_value(RoutingConfig::default()).unwrap();
        document["schema_version"] = (ROUTING_SCHEMA_VERSION + 1).into();
        let contents = serde_json::to_string_pretty(&document).unwrap();
        let issue = check_routing_edit(&contents, path).unwrap_err();
        assert!(issue.message.contains("newer than this build supports"));
        assert_eq!(
            issue.line,
            JsonIndex::new(&contents).line("/schema_version")
        );
    }

    #[test]
    fn a_valid_routing_edit_keeps_its_schema_reference_for_the_daemon() {
        let routing = RoutingConfig {
            json_schema: Some("file:///run/user/1000/kvn/routing.schema.json".into()),
            ..RoutingConfig::default()
        };

        assert_eq!(
            check_routing_edit(&pretty(&routing), Path::new("routing.json")).unwrap(),
            routing
        );
    }

    #[test]
    fn the_cursor_lands_on_the_selected_row_of_the_mode() {
        use crate::app::model::DnsRow;
        for (row, key) in [
            (DnsRow::Proxy, "proxy"),
            (DnsRow::Direct, "direct"),
            (DnsRow::Bootstrap, "server_resolver"),
            (DnsRow::FakeIp, "fakeip_enabled"),
        ] {
            assert_eq!(
                row_pointer(2, RoutingSettingsRow::Dns(row)),
                format!("/modes/2/dns/{key}")
            );
        }
        assert_eq!(row_pointer(2, RoutingSettingsRow::Mode), "/modes/2");
        assert_eq!(
            row_pointer(2, RoutingSettingsRow::Rule(3)),
            "/modes/2/rules/3"
        );
        assert_eq!(row_pointer(2, RoutingSettingsRow::Final), "/modes/2/final");
    }

    #[test]
    fn a_conflict_document_rebases_onto_the_current_file() {
        let base = RoutingConfig::default();
        let rename = |name: &str| {
            let mut routing = base.clone();
            routing.modes[0].name = name.into();
            routing
        };
        let mut session = RoutingEdit {
            selected_mode: None,
            base: RoutingEditBase::Parsed(Box::new(base.clone())),
            json_schema: Some("file:///schema.json".into()),
        };

        let document = session.rebase(rename("Current"), &rename("Edited"));

        assert!(document.contains("<<<<<<< YOUR EDIT"), "{document}");
        assert!(document.contains("\"$schema\": \"file:///schema.json\""));
        assert_eq!(
            session.base,
            RoutingEditBase::Parsed(Box::new(rename("Current")))
        );
    }
}
