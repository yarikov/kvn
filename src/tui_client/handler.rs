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

use crate::app::model::{MainPaneFocus, Model, Overlay};
use crate::app::msg::{IpcCommand, Msg, StateSnapshot};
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
    log_tailer: &'a mut LogTailer,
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
        log_tailer: &'a mut LogTailer,
        event_reader_control: Arc<input::EventReaderControl>,
    ) -> Result<Self> {
        let pane_focus = model.main_pane_focus;
        let toast = ToastState::new(model.status_revision);
        let config_prompt = model.config_issue.as_ref().map(|_| RetryPrompt::default());
        let mut state = Self {
            terminal,
            model,
            client,
            tx,
            log_tailer,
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
        if !crate::ui::layout::logs_visible(state.terminal_area()?)
            && state.pane_focus == MainPaneFocus::Logs
        {
            state.focus_pane(MainPaneFocus::Sources)?;
        }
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
                key::handle(self, key)?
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
                .map(|_| RetryPrompt::default());
            self.config_repair_failure = None;
        }
        let response_to = snapshot.response_to;
        let scroll_result = snapshot.scroll_result;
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
        self.focus_sources_when_logs_hidden()?;
        if self.model.overlay != Overlay::None {
            self.clear_log_selection();
        }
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
            self.focus_sources_when_logs_hidden()?;
        }
        self.log_navigation.expire_if_idle(now);
        self.toast.expire(now);
        let new_lines = self.log_tailer.tail();
        if !new_lines.is_empty() && !self.log_dragging {
            self.log_selection = None;
        }
        for line in new_lines {
            if self.model.logs.len() == crate::app::model::MAX_LOG_LINES {
                self.log_navigation.oldest_log_evicted();
            }
            self.model.push_log(line);
        }
        self.needs_redraw = true;
        Ok(Flow::Continue)
    }

    fn resize(&mut self) -> Result<Flow> {
        self.scroll_queue.cancel();
        self.clear_log_selection();
        self.focus_sources_when_logs_hidden()?;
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
            let action = if issue.retry_migration {
                "retry migration"
            } else {
                "edit file"
            };
            let icon_set = self.model.icon_set();
            self.terminal
                .draw(|frame| prompt.draw(frame, &message, action, icon_set))?;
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

    fn focus_sources_when_logs_hidden(&mut self) -> Result<()> {
        if crate::ui::layout::logs_visible(self.terminal_area()?)
            || self.pane_focus != MainPaneFocus::Logs
        {
            return Ok(());
        }
        self.focus_pane(MainPaneFocus::Sources)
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
