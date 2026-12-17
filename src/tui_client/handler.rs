mod key;
mod mouse;
mod pointer;
mod scroll;
mod toast;
mod wheel;

use std::io;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;

use crate::app::model::{MAX_LOG_LINES, MainPaneFocus, Model, Overlay};
use crate::app::msg::{IpcCommand, LogSessionOffsets, Msg, StateSnapshot};
use crate::ipc::{DaemonConnectionLost, IpcClient};
use crate::services::LogTailer;
use crate::ui::layout::{LogNavigation, LogSelection};
use crate::ui::styles::Theme;

use super::editor::retry::RetryPrompt;
use super::{
    TuiExit, apply_snapshot, apply_terminal_colors, check_config, input, snapshot_is_compatible,
};
use key::GoFirstSequence;
use pointer::{ClickTracker, PointerShape, update_pointer_shape};
use toast::{ToastKey, ToastState};
use wheel::WheelAccelerator;

pub(super) const IPC_INTERACTION_TIMEOUT: Duration = Duration::from_secs(2);
const DAEMON_RECONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum Flow {
    Continue,
    WaitForDaemonExit { deadline: Instant },
    Exit(TuiExit),
}

pub(super) struct ClientLoop<'a> {
    terminal: &'a mut Terminal<CrosstermBackend<io::Stdout>>,
    model: &'a mut Model,
    client: &'a mut IpcClient,
    tx: Sender<Msg>,
    log_session_offsets: Option<LogSessionOffsets>,
    log_tailer: Option<LogTailer>,
    event_reader_control: Arc<input::EventReaderControl>,
    pane_focus: MainPaneFocus,
    pending_focus: Option<pointer::PendingFocus>,
    log_navigation: LogNavigation,
    log_selection: Option<LogSelection>,
    log_dragging: bool,
    go_first_sequence: GoFirstSequence,
    last_support_link_press: Option<(&'static str, Instant)>,
    toast: ToastState,
    pointer_shape: PointerShape,
    mouse_position: Option<(u16, u16)>,
    click_tracker: ClickTracker,
    wheel: WheelAccelerator,
    scroll_queue: scroll::ScrollQueue,
    pending_error_status_clear: Option<u64>,
    unreported_error: Option<String>,
    needs_redraw: bool,
    config_prompt: Option<RetryPrompt>,
    config_repair_failure: Option<String>,
    exit_on_next_cancel: bool,
}

impl<'a> ClientLoop<'a> {
    pub(super) fn new(
        terminal: &'a mut Terminal<CrosstermBackend<io::Stdout>>,
        model: &'a mut Model,
        client: &'a mut IpcClient,
        tx: Sender<Msg>,
        log_session_offsets: Option<LogSessionOffsets>,
        event_reader_control: Arc<input::EventReaderControl>,
    ) -> Result<Self> {
        let pane_focus = model.main_pane_focus;
        let toast = ToastState::new(model.status_revision);
        let config_prompt = model
            .config_issue
            .as_ref()
            .map(RetryPrompt::for_config_issue);
        let mut state = Self {
            terminal,
            model,
            client,
            tx,
            log_session_offsets,
            log_tailer: None,
            event_reader_control,
            pane_focus,
            pending_focus: None,
            log_navigation: LogNavigation::default(),
            log_selection: None,
            log_dragging: false,
            go_first_sequence: GoFirstSequence::default(),
            last_support_link_press: None,
            toast,
            pointer_shape: PointerShape::Default,
            mouse_position: None,
            click_tracker: ClickTracker::default(),
            wheel: WheelAccelerator::default(),
            scroll_queue: scroll::ScrollQueue::default(),
            pending_error_status_clear: None,
            unreported_error: None,
            needs_redraw: false,
            config_prompt,
            config_repair_failure: None,
            exit_on_next_cancel: false,
        };
        state
            .toast
            .observe_omakvn(&state.model.omakvn, Instant::now());
        state.sync_log_pane()?;
        Ok(state)
    }

    pub(super) fn initial_draw(&mut self) -> Result<()> {
        self.draw()
    }

    pub(super) fn handle(&mut self, msg: Msg) -> Result<Flow> {
        match self.dispatch(msg) {
            Err(error) if error.downcast_ref::<DaemonConnectionLost>().is_some() => {
                Ok(Flow::Continue)
            }
            result => result,
        }
    }

    fn dispatch(&mut self, msg: Msg) -> Result<Flow> {
        self.needs_redraw = false;
        let flow = match msg {
            Msg::Mouse(mouse) if self.config_prompt.is_none() => mouse::handle(self, mouse)?,
            Msg::Paste(text) if self.config_prompt.is_none() => self.paste(text)?,
            Msg::Key(key) => {
                self.scroll_queue.cancel();
                let prompt_open = self.config_prompt.is_some();
                let flow = key::handle(self, key)?;
                if prompt_open != self.config_prompt.is_some() {
                    self.sync_log_pane()?;
                }
                flow
            }
            Msg::StateUpdate { snapshot, .. } => self.apply_state_update(*snapshot)?,
            Msg::IpcReadFailed { message, .. } => anyhow::bail!(message),
            Msg::DaemonDisconnected => self.reconnect()?,
            Msg::Tick => self.tick()?,
            Msg::Resize => self.resize()?,
            Msg::ThemeChanged(theme) if self.model.config.settings.follows_omarchy_theme() => {
                self.change_theme(theme)
            }
            _ => Flow::Continue,
        };
        if matches!(flow, Flow::Continue) && self.needs_redraw {
            self.draw()?;
            if let Some(status_revision) = self.pending_error_status_clear.take() {
                self.client
                    .send(&IpcCommand::ClearErrorStatus { status_revision })?;
            }
        }
        Ok(flow)
    }

    fn paste(&mut self, text: String) -> Result<Flow> {
        if self.model.overlay == Overlay::None && self.pane_focus == MainPaneFocus::Sources {
            self.client.send(&IpcCommand::Paste { text })?;
        }
        Ok(Flow::Continue)
    }

    fn apply_state_update(&mut self, snapshot: StateSnapshot) -> Result<Flow> {
        self.pane_focus = pointer::reconcile_pane_focus(
            &mut self.pending_focus,
            snapshot.response_to,
            snapshot.main_pane_focus,
            Instant::now(),
        );
        self.pending_error_status_clear = self.toast.observe(
            snapshot.status_revision,
            &snapshot.status_events,
            Instant::now(),
        );
        let old_context = crate::app::scroll::context(self.model.overlay);
        if self.model.config_issue != snapshot.config_issue {
            self.config_prompt = snapshot
                .config_issue
                .as_ref()
                .map(RetryPrompt::for_config_issue);
            self.config_repair_failure = None;
        }
        let response_to = snapshot.response_to;
        let scroll_result = snapshot.scroll_result;
        self.log_session_offsets = snapshot.log_session_offsets;
        apply_snapshot(self.model, snapshot);
        self.toast
            .observe_omakvn(&self.model.omakvn, Instant::now());
        if old_context != crate::app::scroll::context(self.model.overlay) {
            self.scroll_queue.cancel();
            self.model.overlay_scroll = None;
        }
        if self
            .scroll_queue
            .acknowledge(response_to, self.model.overlay)
            && let Some(position) = scroll_result
        {
            if self.model.overlay == Overlay::None {
                self.model.sources_scroll = position.start;
            } else {
                self.model.overlay_scroll = Some(position.start);
            }
        }
        scroll::send_next(self)?;
        self.sync_log_pane()?;
        self.refresh_pointer_shape()?;
        self.needs_redraw = true;
        Ok(Flow::Continue)
    }

    fn reconnect(&mut self) -> Result<Flow> {
        let attached = reattach(self.tx.clone()).map_err(|error| {
            anyhow::anyhow!("Lost connection to the kvn daemon and could not reconnect: {error:#}")
        })?;
        let (client, snapshot) = match attached {
            Reattached::Attached(client, snapshot) => (client, *snapshot),
            Reattached::OtherVersion(executable) => {
                return Ok(Flow::Exit(TuiExit::Relaunch(executable)));
            }
        };
        *self.client = client;
        self.scroll_queue.cancel();
        self.pending_focus = None;
        self.toast.reattach(snapshot.status_revision);
        let flow = self.apply_state_update(snapshot)?;
        if let Some(message) = self.unreported_error.take() {
            self.report_error(message)?;
        }
        Ok(flow)
    }

    fn report_error(&mut self, message: String) -> Result<()> {
        match self.client.send(&IpcCommand::ClientError {
            message: message.clone(),
        }) {
            Err(error) if error.downcast_ref::<DaemonConnectionLost>().is_some() => {
                self.unreported_error = Some(message);
                Ok(())
            }
            result => result,
        }
    }

    fn tick(&mut self) -> Result<Flow> {
        let now = Instant::now();
        if self.scroll_queue.expire(now) {
            self.toast
                .show_info(ToastKey::Scroll, "Scrolling timed out; try again", now);
        }
        if pointer::expire_pane_focus(&mut self.pending_focus, now) {
            self.pane_focus = self.model.main_pane_focus;
            self.sync_log_pane()?;
        }
        self.toast.expire(now);
        self.poll_logs(now);
        self.needs_redraw = true;
        Ok(Flow::Continue)
    }

    fn poll_logs(&mut self, now: Instant) {
        let Some(tailer) = &mut self.log_tailer else {
            return;
        };
        self.log_navigation.expire_if_idle(now);
        let new_lines = tailer.tail();
        if !new_lines.is_empty() && !self.log_dragging {
            self.log_selection = None;
        }
        for line in new_lines {
            if self.model.logs.len() == MAX_LOG_LINES {
                self.log_navigation.oldest_log_evicted();
            }
            self.model.push_log(line);
        }
    }

    fn resize(&mut self) -> Result<Flow> {
        self.scroll_queue.cancel();
        self.clear_log_selection();
        self.sync_log_pane()?;
        self.refresh_pointer_shape()?;
        self.needs_redraw = true;
        Ok(Flow::Continue)
    }

    fn change_theme(&mut self, theme: Theme) -> Flow {
        let previous = (
            self.model.theme.palette_foreground(),
            self.model.theme.palette_background(),
        );
        self.model.theme = theme;
        let current = (
            self.model.theme.palette_foreground(),
            self.model.theme.palette_background(),
        );
        if current != previous {
            apply_terminal_colors(current.0, current.1);
        }
        self.needs_redraw = true;
        Flow::Continue
    }

    fn draw(&mut self) -> Result<()> {
        if let Some(prompt) = &mut self.config_prompt
            && let Some(issue) = &self.model.config_issue
        {
            let mut message = format!("{}\n\n{}", issue.blocked_message(), issue.details.message);
            if let Some(failure) = &self.config_repair_failure {
                message.push_str("\n\n");
                message.push_str(failure);
            }
            let icon_set = self.model.icon_set();
            self.terminal
                .draw(|frame| prompt.draw(frame, &message, icon_set))?;
            return Ok(());
        }
        let area = self.terminal_area()?;
        crate::ui::layout::sync_sources_scroll(self.model, area);
        crate::ui::layout::sync_overlay_scroll(self.model, area);
        let model = &*self.model;
        let pane_focus = self.pane_focus;
        let log_navigation = &self.log_navigation;
        let log_selection = self.log_selection.as_ref();
        let toasts = self.toast.statuses();
        self.terminal.draw(|frame| {
            crate::ui::layout::draw_with_toast(
                frame,
                model,
                pane_focus,
                Some(log_navigation),
                log_selection,
                &toasts,
            )
        })?;
        Ok(())
    }

    fn terminal_area(&self) -> Result<Rect> {
        Ok(self.terminal.size()?.into())
    }

    fn focus_pane(&mut self, focus: MainPaneFocus) -> Result<()> {
        if self.pane_focus == focus {
            return Ok(());
        }
        let request_id = self
            .client
            .send_request(&IpcCommand::SetMainPaneFocus { focus })?;
        self.pending_focus = Some(pointer::PendingFocus::new(
            request_id,
            focus,
            Instant::now(),
        ));
        self.pane_focus = focus;
        self.needs_redraw = true;
        Ok(())
    }

    fn sync_log_pane(&mut self) -> Result<()> {
        let area = self.terminal_area()?;
        let visible = self.config_prompt.is_none()
            && crate::ui::layout::terminal_size_supported(area)
            && crate::ui::layout::logs_visible(self.model, area);
        sync_log_tailer(
            &mut self.log_tailer,
            self.model,
            self.log_session_offsets,
            visible,
        );
        if !visible || self.model.overlay != Overlay::None {
            self.clear_log_selection();
        }
        if !visible {
            self.log_navigation = LogNavigation::default();
            self.focus_pane(MainPaneFocus::Sources)?;
        }
        Ok(())
    }

    fn clear_log_selection(&mut self) {
        self.log_selection = None;
        self.log_dragging = false;
    }

    fn refresh_pointer_shape(&mut self) -> Result<Option<usize>> {
        update_pointer_shape(
            self.terminal,
            self.model,
            self.mouse_position,
            &mut self.pointer_shape,
        )
    }

    fn forward_key(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::{KeyCode, KeyModifiers};

        let (code, char) = match key.code {
            KeyCode::Char(c) => ("Char".to_string(), Some(c)),
            other => (format!("{:?}", other), None),
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        self.client.send(&IpcCommand::Key {
            code,
            char,
            ctrl,
            alt,
        })
    }
}

fn sync_log_tailer(
    tailer: &mut Option<LogTailer>,
    model: &mut Model,
    offsets: Option<LogSessionOffsets>,
    visible: bool,
) {
    if visible == tailer.is_some() {
        return;
    }
    if !visible {
        *tailer = None;
        model.logs = Default::default();
        return;
    }
    let mut reader = LogTailer::new(vec![
        (crate::paths::app_log_path(), "[app]"),
        (crate::paths::singbox_log_path(), "[sb]"),
    ]);
    if let Some(offsets) = offsets {
        model.logs = reader
            .load_history(&[offsets.app, offsets.singbox], MAX_LOG_LINES)
            .into();
    }
    *tailer = Some(reader);
}

enum Reattached {
    Attached(IpcClient, Box<StateSnapshot>),
    OtherVersion(std::path::PathBuf),
}

fn reattach(tx: Sender<Msg>) -> Result<Reattached> {
    anyhow::ensure!(
        crate::ipc::wait_for_daemon(DAEMON_RECONNECT_TIMEOUT),
        "the daemon is not running"
    );
    let mut client = IpcClient::connect()?;
    client.send(&IpcCommand::Attach)?;
    let value = client.read_snapshot_value(IPC_INTERACTION_TIMEOUT)?;
    if !snapshot_is_compatible(&value) {
        return Ok(Reattached::OtherVersion(client.daemon_executable()?));
    }
    let snapshot = check_config(&mut client)?;
    client.spawn_reader(tx)?;
    Ok(Reattached::Attached(client, Box::new(snapshot)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard, model_with_profiles};
    use std::fs;

    #[test]
    fn log_tailer_only_runs_while_visible_and_reloads_history_on_reopen() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state = EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        let path = crate::paths::app_log_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old\nfirst\n").unwrap();
        let offsets = Some(LogSessionOffsets { app: 4, singbox: 0 });
        let mut model = model_with_profiles(vec![]);
        let mut tailer = None;

        sync_log_tailer(&mut tailer, &mut model, offsets, false);
        assert!(tailer.is_none());
        assert!(model.logs.is_empty());

        sync_log_tailer(&mut tailer, &mut model, offsets, true);
        assert_eq!(model.logs, ["[app] first"]);
        fs::write(&path, "old\nfirst\nsecond\n").unwrap();
        sync_log_tailer(&mut tailer, &mut model, offsets, true);
        assert_eq!(tailer.as_mut().unwrap().tail(), ["[app] second"]);

        sync_log_tailer(&mut tailer, &mut model, offsets, false);
        assert!(tailer.is_none());
        assert!(model.logs.is_empty());
        fs::write(&path, "old\nfirst\nsecond\nthird\n").unwrap();
        sync_log_tailer(&mut tailer, &mut model, offsets, true);
        assert_eq!(model.logs, ["[app] first", "[app] second", "[app] third"]);
        assert!(tailer.unwrap().tail().is_empty());
    }
}
