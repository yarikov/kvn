use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use super::{
    EditSession, EditorOutcome, EditorSnapshot, ExternalEditor, edit_until_saved, finish_edit,
    unresolved_conflicts,
};
use crate::app::msg::{ConfigEditResult, IpcCommand};
use crate::config::repair::{self, EditIssue, RepairFile};

struct RepairEdit<'a> {
    file: RepairFile,
    path: &'a Path,
    original: &'a [u8],
}

impl EditSession for RepairEdit<'_> {
    type Document = String;

    fn check(&self, contents: &str, _: &Path) -> Result<String, EditIssue> {
        unresolved_conflicts(contents)
            .and_then(|()| repair::check_edit(self.file, contents, self.path))
            .map(|()| contents.to_owned())
            .map_err(|issue| EditIssue {
                message: format!("{}\n\n{}", self.file.name(), issue.message),
                line: issue.line,
            })
    }

    fn submit(&self, edited: &String) -> Result<ConfigEditResult<String>> {
        let mut client = crate::ipc::IpcClient::connect()?;
        let request = client.send_request(&IpcCommand::RepairConfig {
            file: self.file,
            original: self.original.to_vec(),
            edited: edited.clone(),
        })?;
        let snapshot = client
            .read_response(request, Duration::from_secs(10))
            .context("Could not confirm whether the repaired configuration was saved")?;
        Ok(match snapshot.config_repair_error {
            Some(message) => ConfigEditResult::Failed { message },
            None => ConfigEditResult::Saved,
        })
    }

    fn rebase(&mut self, _: String, _: &String) -> String {
        unreachable!("a repair requires the original file revision")
    }
}

pub(in crate::tui_client) fn open_repair_editor(
    file: RepairFile,
    editor: &mut ExternalEditor<'_>,
) -> Result<EditorOutcome> {
    let path = file.path()?;
    let original = fs::read(&path).with_context(|| format!("Failed to read {path:?}"))?;
    let line = std::str::from_utf8(&original).ok().and_then(|contents| {
        repair::check_edit(file, contents, &path)
            .err()
            .and_then(|issue| issue.line)
    });
    let runtime = crate::paths::ensure_kvn_runtime_dir()?;
    let mut temporary = tempfile::Builder::new()
        .prefix(file.name().trim_end_matches(".json"))
        .suffix(".json")
        .tempfile_in(runtime)?;
    temporary.write_all(&original)?;
    let (_, snapshot_path) = temporary.keep()?;
    let snapshot = EditorSnapshot {
        path: snapshot_path.clone(),
        remove_on_drop: true,
        recovery_kind: file.invalid_edit(),
    };
    let mut session = RepairEdit {
        file,
        path: &path,
        original: &original,
    };
    let result = edit_until_saved(&snapshot_path, &mut session, editor, line, &original);
    finish_edit(snapshot, &original, result)
}
