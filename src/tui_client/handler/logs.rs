use std::time::Instant;

use crate::app::model::{MAX_LOG_LINES, Model, Overlay};
use crate::app::msg::LogSessionOffsets;
use crate::services::LogTailer;
use crate::ui::layout::{LogNavigation, LogSelection};

pub(super) struct LogPane {
    pub(super) session_offsets: Option<LogSessionOffsets>,
    pub(super) navigation: LogNavigation,
    pub(super) selection: Option<LogSelection>,
    tailer: Option<LogTailer>,
}

impl LogPane {
    pub(super) fn new(session_offsets: Option<LogSessionOffsets>) -> Self {
        Self {
            session_offsets,
            navigation: LogNavigation::default(),
            selection: None,
            tailer: None,
        }
    }

    pub(super) fn show(&mut self, model: &mut Model) {
        if model.overlay != Overlay::None {
            self.selection = None;
        }
        if self.tailer.is_some() {
            return;
        }
        let mut tailer = LogTailer::new(vec![
            (crate::paths::app_log_path(), "[app]"),
            (crate::paths::singbox_log_path(), "[sb]"),
        ]);
        if let Some(offsets) = self.session_offsets {
            model.logs = tailer
                .load_history(&[offsets.app, offsets.singbox], MAX_LOG_LINES)
                .into();
        }
        self.tailer = Some(tailer);
    }

    pub(super) fn hide(&mut self, model: &mut Model) {
        if self.tailer.is_some() {
            *self = Self::new(self.session_offsets);
            model.logs = Default::default();
        }
    }

    pub(super) fn poll(&mut self, model: &mut Model, now: Instant) {
        let Some(tailer) = &mut self.tailer else {
            return;
        };
        self.navigation.expire_if_idle(now);
        for line in tailer.tail() {
            if model.logs.len() == MAX_LOG_LINES {
                self.navigation.oldest_log_evicted();
            }
            model.push_log(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard, model_with_profiles};
    use std::fs;
    use std::io::{Seek, Write};

    #[test]
    fn log_tailer_only_runs_while_visible_and_reloads_history_on_reopen() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state = EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        let path = crate::paths::app_log_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        writeln!(file, "old").unwrap();
        let mut pane = LogPane::new(Some(LogSessionOffsets {
            app: file.stream_position().unwrap(),
            singbox: 0,
        }));
        writeln!(file, "first").unwrap();
        let mut model = model_with_profiles(vec![]);

        pane.poll(&mut model, Instant::now());
        assert!(pane.tailer.is_none());
        assert!(model.logs.is_empty());

        pane.show(&mut model);
        assert_eq!(model.logs, ["[app] first"]);
        writeln!(file, "second").unwrap();
        pane.show(&mut model);
        assert_eq!(model.logs, ["[app] first"]);
        pane.poll(&mut model, Instant::now());
        assert_eq!(model.logs, ["[app] first", "[app] second"]);

        pane.hide(&mut model);
        assert!(pane.tailer.is_none());
        writeln!(file, "third").unwrap();
        pane.poll(&mut model, Instant::now());
        assert!(model.logs.is_empty());

        pane.show(&mut model);
        pane.poll(&mut model, Instant::now());
        assert_eq!(model.logs, ["[app] first", "[app] second", "[app] third"]);
    }
}
