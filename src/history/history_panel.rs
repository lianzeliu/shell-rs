use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::PopupMenu,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::local::LocalHistory;
use super::model::Entry;
use super::reading::{self, LIMIT, Parsed, Reading, Shell};
use crate::app::{
    CatalogIcon, ChooseHistoryFile, ClearLocalHistory, CopyCommand, DeleteLocalHistoryCommand,
    EnterCommand, RefreshHistory,
};
use crate::i18n::{UiLocale, t, tn};
use crate::shared::command_tooltip;
use crate::terminal::{ExecOutput, ExecTarget, RemoteTerminalId, exec_output};

/// How long a terminal not connected is left before it is asked again.
const RETRY: Duration = Duration::from_secs(2);

/// 历史命令: the commands run on the host of the terminal in front, the
/// newest first, each once. A click puts one on the terminal's input
/// line to edit; 执行 runs it there.
///
/// First the 本机记录, the last twenty run in ShellRS's own terminals on
/// that host, kept on this computer: they are there at once, connected
/// or not, and for a local terminal and a host nothing runs beside
/// (Telnet, serial, a bastion link, Windows) they are the whole list.
/// Then the history file of the host's login shell (bash's
/// `~/.bash_history`, zsh's `~/.zsh_history`, fish's, ash's; see
/// [`reading::command`]), read beside the shell on the SSH terminal's
/// own connection: no second login. A command the 本机记录 holds is not
/// listed again from the file. A host with more than one history file
/// lists them on the file's name, to read another: the host keeps the
/// one picked.
///
/// The file is read when the panel comes on screen and again on 刷新.
/// What each terminal's host showed last is kept, so coming back to a
/// terminal shows its list at once while it is read again. The search
/// stays as it is from one terminal to the next.
pub struct HistoryPanel {
    target: Option<ExecTarget>,
    /// Whose 本机记录 shows: the host's key, `local` for this computer's
    /// terminals, none with no terminal in front.
    key: Option<String>,
    /// Whether the host's history file is read beside the terminal: an
    /// SSH terminal of a host that is not Windows and has a channel to
    /// spare.
    read_remote: bool,
    /// The history file the target's host was told to read, `None` for the
    /// one found by itself.
    picked: Option<SharedString>,
    active: bool,
    /// The commands kept on this computer, every host's.
    local: LocalHistory,
    hosts: HashMap<RemoteTerminalId, HostState>,
    /// The reading on its way; dropping it stops it.
    reading: Option<Task<()>>,
    /// Whether a reading is on its way.
    loading: bool,
    search: Entity<InputState>,
    query: String,
    scroll_handle: UniformListScrollHandle,
    /// The command a right click landed on, and whether the 本机记录
    /// holds it, for the list's menu; `None` off every command.
    menu_hit: Rc<RefCell<Option<(String, bool)>>>,
    /// The workspace's focus handle: the panel's buttons dispatch on it, so
    /// they work whatever is focused.
    dispatch: FocusHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

#[derive(Default)]
struct HostState {
    history: Option<Rc<Reading>>,
    problem: Option<Problem>,
}

#[derive(Clone, Debug, PartialEq)]
enum Problem {
    /// The terminal is not connected, so there is no connection to read on.
    NotConnected,
    /// No history file of bash, zsh, fish or ash to read.
    Missing,
    /// No `sh` to run the command: Windows.
    Unsupported,
    /// The command did not run, or did not finish.
    Failed(String),
}

impl HistoryPanel {
    pub fn new(dispatch: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("history.panel.search"))
                .clean_on_escape()
        });
        let subscriptions = vec![
            cx.observe_global_in::<UiLocale>(window, |this, window, cx| {
                this.search.update(cx, |search, cx| {
                    search.set_placeholder(t!("history.panel.search"), window, cx)
                });
            }),
            cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = input.read(cx).value().to_string();
                    this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }),
        ];
        Self {
            target: None,
            key: None,
            read_remote: false,
            picked: None,
            active: false,
            local: LocalHistory::default(),
            hosts: HashMap::new(),
            reading: None,
            loading: false,
            search,
            query: String::new(),
            scroll_handle: UniformListScrollHandle::new(),
            menu_hit: Rc::new(RefCell::new(None)),
            dispatch,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// Keep the 本机记录 at `path` from now on, reading what is there:
    /// the app's to call, not tests'.
    pub fn keep_local(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.local = LocalHistory::load(path);
        cx.notify();
    }

    /// `command` ran on the host `key` names: keep it in its 本机记录.
    pub fn record(&mut self, key: &str, command: &str, cx: &mut Context<Self>) {
        self.local
            .record(key, command, chrono::Utc::now().timestamp());
        cx.notify();
    }

    /// 清空本机记录: take the commands kept of the host in front out.
    pub fn clear_local(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.key.clone() {
            self.local.clear(&key);
            cx.notify();
        }
    }

    /// Take `command` out of the 本机记录 of the host in front.
    pub fn remove_local(&mut self, command: &str, cx: &mut Context<Self>) {
        if let Some(key) = self.key.clone() {
            self.local.remove(&key, command);
            cx.notify();
        }
    }

    /// Show `key`'s 本机记录, and read `target`'s host's history file
    /// when `read_remote` and `active`, the panel showing it; again when
    /// the host was told to read another file, `picked` (`None` for the
    /// one found by itself).
    pub fn set_target(
        &mut self,
        target: Option<ExecTarget>,
        key: Option<String>,
        picked: Option<SharedString>,
        read_remote: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if self.target == target
            && self.key == key
            && self.picked == picked
            && self.read_remote == read_remote
            && self.active == active
        {
            return;
        }
        self.target = target;
        self.key = key;
        self.picked = picked;
        self.read_remote = read_remote;
        self.active = active;
        self.read(cx);
        cx.notify();
    }

    /// Read the history again: 刷新.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.read(cx);
        cx.notify();
    }

    /// Start reading the target's host over, or stop when there is nothing
    /// to read. A terminal not connected is asked again every little while,
    /// so its history comes once it connects.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        self.loading = false;
        let Some(target) = self
            .target
            .clone()
            .filter(|_| self.active && self.read_remote)
        else {
            return;
        };
        self.loading = true;
        let command = reading::command(self.picked.as_deref());
        self.reading = Some(cx.spawn(async move |this, cx| {
            loop {
                let reply = this.update(cx, |_, cx| {
                    let view = target.view.upgrade()?;
                    view.read(cx).exec(command.clone(), cx)
                });
                let Ok(reply) = reply else { return };
                let answer = match reply {
                    Some(reply) => exec_output(reply, cx).await,
                    None => None,
                };
                let connected = answer.is_some();
                if this
                    .update(cx, |this, cx| {
                        this.record_reading(target.terminal, answer, cx)
                    })
                    .is_err()
                    || connected
                {
                    return;
                }
                cx.background_executor().timer(RETRY).await;
            }
        }));
    }

    fn record_reading(
        &mut self,
        terminal: RemoteTerminalId,
        answer: Option<ExecOutput>,
        cx: &mut Context<Self>,
    ) {
        let host = self.hosts.entry(terminal).or_default();
        host.problem = match answer {
            None => Some(Problem::NotConnected),
            Some(Err(error)) => Some(Problem::Failed(error)),
            Some(Ok(output)) => match reading::parse(&output) {
                Parsed::History(reading) => {
                    host.history = Some(Rc::new(reading));
                    None
                }
                Parsed::Missing => {
                    host.history = None;
                    Some(Problem::Missing)
                }
                Parsed::Unsupported => Some(Problem::Unsupported),
            },
        };
        // Not connected, it keeps asking; the spinner stops all the same.
        self.loading = false;
        cx.notify();
    }

    /// The commands to list: the 本机记录 of the host in front, then the
    /// host's history file's, the ones already kept here left out.
    fn entries(&self, reading: Option<&Reading>) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
            .key
            .as_deref()
            .map(|key| self.local.entries(key))
            .unwrap_or_default()
            .iter()
            .map(|entry| Entry {
                command: entry.command.clone(),
                last_run: Some(entry.at),
                runs: 1,
                local: true,
            })
            .collect();
        if let Some(reading) = reading {
            let kept: HashSet<String> = entries.iter().map(|entry| entry.command.clone()).collect();
            entries.extend(
                reading
                    .history
                    .entries()
                    .iter()
                    .filter(|entry| !kept.contains(&entry.command))
                    .cloned(),
            );
        }
        entries
    }

    fn render_list(
        &self,
        reading: Option<Rc<Reading>>,
        problem: Option<Problem>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let entries = Rc::new(self.entries(reading.as_deref()));
        let local_count = entries.iter().filter(|entry| entry.local).count();
        let words: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let rows = Rc::new(
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    let command = entry.command.to_lowercase();
                    words.iter().all(|word| command.contains(word.as_str()))
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>(),
        );
        let count = tn!("history.panel.count", entries.len());
        let local =
            (local_count > 0).then(|| tn!("history.panel.local_count", local_count).to_string());
        let summary = match (&local, &reading) {
            (Some(local), Some(reading)) => format!("{local} · {count} · {}", reading.file),
            (Some(local), None) => local.clone(),
            (None, Some(reading)) => format!("{count} · {}", reading.file),
            (None, None) => count.to_string(),
        };
        // Why the file's list lags the terminal: fish writes it at once,
        // and the 本机记录 above it does not lag at all.
        let note_text = reading.as_ref().and_then(|reading| match reading.shell {
            Shell::Bash => Some(t!("history.panel.note.bash")),
            Shell::Zsh => Some(t!("history.panel.note.zsh")),
            Shell::Ash => Some(t!("history.panel.note.ash")),
            Shell::Fish => None,
        });
        let refresh = self.dispatch.clone();
        let clear = self.dispatch.clone();
        let header = v_flex()
            .flex_shrink_0()
            .px_3()
            .pt_3()
            .pb_2()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .id("history-summary")
                            .test_support()
                            .aria_label(summary.clone())
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .map(|line| match &reading {
                                Some(reading) if reading.found.len() > 1 => {
                                    let before = match &local {
                                        Some(local) => format!("{local} · {count} ·"),
                                        None => format!("{count} ·"),
                                    };
                                    line.gap_1()
                                        .child(div().flex_shrink_0().child(before))
                                        .child(self.render_file_picker(reading))
                                }
                                _ => line.child(div().min_w_0().truncate().child(summary)),
                            }),
                    )
                    .when(local_count > 0, |row| {
                        row.child(
                            Button::new("history-clear-local")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(CatalogIcon::Eraser))
                                .tooltip(t!("history.panel.clear_local"))
                                .accessibility_label(t!("history.panel.clear_local"))
                                .on_click(move |_, window, cx| {
                                    clear.dispatch_action(&ClearLocalHistory, window, cx)
                                }),
                        )
                    })
                    .when(self.read_remote, |row| {
                        row.child(
                            Button::new("history-refresh")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(CatalogIcon::RefreshCw))
                                .loading(self.loading)
                                .tooltip(t!("tools.refresh"))
                                .accessibility_label(t!("tools.refresh"))
                                .on_click(move |_, window, cx| {
                                    refresh.dispatch_action(&RefreshHistory, window, cx)
                                }),
                        )
                    }),
            )
            .when_some(problem, |header, problem| {
                header.child(render_problem(&problem, cx))
            })
            .when(
                reading
                    .as_ref()
                    .is_some_and(|reading| reading.history.truncated()),
                |header| {
                    header.child(note(
                        "history-truncated",
                        t!("history.panel.truncated", size = LIMIT / 1024),
                        cx,
                    ))
                },
            )
            .when_some(note_text, |header, text| {
                header.child(note("history-note", text, cx))
            })
            .child(
                Input::new(&self.search)
                    .id("history-search")
                    .small()
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).small()),
            );

        let clear_hit = self.menu_hit.clone();
        let menu_hit = self.menu_hit.clone();
        // The scrollbar goes on the list's box, which does not scroll: on
        // the scrolled rows it would scroll away with them. The menu hangs
        // off the box too, not off the rows, which are drawn after layout
        // (see the host tree).
        let list = div()
            .id("history-list")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .map(|list| {
                if rows.is_empty() {
                    let empty = if self.query.trim().is_empty() {
                        t!("history.panel.empty")
                    } else {
                        t!("history.panel.no_match")
                    };
                    list.child(
                        div()
                            .id("history-empty")
                            .test_support()
                            .aria_label(empty.clone())
                            .py_8()
                            .text_sm()
                            .text_center()
                            .text_color(cx.theme().muted_foreground)
                            .child(empty),
                    )
                } else {
                    let count = rows.len();
                    let (hit, focus, dispatch) = (
                        self.menu_hit.clone(),
                        self.focus_handle.clone(),
                        self.dispatch.clone(),
                    );
                    let now = chrono::Utc::now().timestamp();
                    list.child(
                        uniform_list("history-entries", count, move |range, _, cx| {
                            range
                                .map(|index| {
                                    let entry = &entries[rows[index]];
                                    div().px_3().pt_2().child(render_entry(
                                        entry,
                                        now,
                                        hit.clone(),
                                        focus.clone(),
                                        dispatch.clone(),
                                        cx,
                                    ))
                                })
                                .collect::<Vec<_>>()
                        })
                        .size_full()
                        .pb_3()
                        .track_scroll(&self.scroll_handle),
                    )
                }
            })
            .vertical_scrollbar(&self.scroll_handle)
            .capture_any_mouse_down(move |event, _, _| {
                if matches!(event.button, MouseButton::Left | MouseButton::Right) {
                    clear_hit.borrow_mut().take();
                }
            })
            .context_menu(move |menu, _, _| build_context_menu(menu_hit.borrow().clone(), menu));
        v_flex().size_full().child(header).child(list)
    }
}

impl HistoryPanel {
    /// The file read, a button listing the host's history files to read
    /// another, each with its shell.
    fn render_file_picker(&self, reading: &Reading) -> impl IntoElement {
        let (found, current, dispatch) = (
            reading.found.clone(),
            reading.file.clone(),
            self.dispatch.clone(),
        );
        Button::new("history-file")
            .ghost()
            .xsmall()
            .min_w_0()
            .label(reading.file.clone())
            .dropdown_caret(true)
            .tooltip(t!("history.panel.pick_file"))
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.action_context(dispatch.clone());
                for (shell, file) in &found {
                    menu = menu.menu_with_check(
                        format!("{file} · {}", shell.name()),
                        *file == current,
                        Box::new(ChooseHistoryFile(file.clone())),
                    );
                }
                menu
            })
    }
}

impl Focusable for HistoryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self
            .target
            .as_ref()
            .and_then(|target| self.hosts.get(&target.terminal));
        let reading = host.and_then(|host| host.history.clone());
        let problem = host.and_then(|host| host.problem.clone());
        let local = self
            .key
            .as_deref()
            .is_some_and(|key| !self.local.entries(key).is_empty());
        v_flex()
            .id("history")
            .test_support()
            .track_focus(&self.focus_handle)
            .size_full()
            .map(|panel| match (reading, problem) {
                // The 本机记录 shows whatever the file's reading made of
                // it; the failure goes above the list. A list from before
                // a failed reading still says something too.
                (reading, problem)
                    if local
                        || reading.is_some()
                        || !self.read_remote
                        || matches!(problem, Some(Problem::Failed(_))) =>
                {
                    panel.child(self.render_list(reading, problem, cx))
                }
                (_, Some(problem)) => panel.child(div().p_3().child(render_problem(&problem, cx))),
                (_, None) => panel.child(
                    h_flex()
                        .id("history-loading")
                        .test_support()
                        .gap_2()
                        .justify_center()
                        .py_8()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new().small())
                        .child(t!("tools.reading")),
                ),
            })
    }
}

fn render_problem(problem: &Problem, cx: &App) -> impl IntoElement {
    let (text, color) = match problem {
        Problem::NotConnected => (
            t!("history.panel.not_connected"),
            cx.theme().muted_foreground,
        ),
        Problem::Missing => (t!("history.panel.missing"), cx.theme().muted_foreground),
        Problem::Unsupported => (t!("history.panel.unsupported"), cx.theme().muted_foreground),
        Problem::Failed(error) => (t!("tools.read_failed", error = error), cx.theme().danger),
    };
    div()
        .id("history-message")
        .test_support()
        .aria_label(text.clone())
        .text_sm()
        .text_color(color)
        .child(text)
}

/// A line under the summary.
fn note(id: &'static str, text: SharedString, cx: &App) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn build_context_menu(hit: Option<(String, bool)>, menu: PopupMenu) -> PopupMenu {
    let Some((command, local)) = hit else {
        return menu;
    };
    let menu = menu
        .menu_with_icon(
            t!("tools.menu.insert"),
            Icon::new(CatalogIcon::SquareTerminal),
            Box::new(EnterCommand {
                command: command.clone(),
                run: false,
            }),
        )
        .menu_with_icon(
            t!("tools.run"),
            Icon::new(CatalogIcon::Play),
            Box::new(EnterCommand {
                command: command.clone(),
                run: true,
            }),
        )
        .separator()
        .menu_with_icon(
            t!("history.menu.copy"),
            Icon::new(IconName::Copy),
            Box::new(CopyCommand(command.clone())),
        );
    if local {
        menu.menu_with_icon(
            t!("history.menu.delete_local"),
            Icon::new(CatalogIcon::Trash),
            Box::new(DeleteLocalHistoryCommand(command)),
        )
    } else {
        menu
    }
}

/// A command's card: the command on one line, when it last ran and how
/// often below. Every card has the same lines, so they are all as tall as
/// the list takes them to be.
fn render_entry(
    entry: &Entry,
    now: i64,
    menu_hit: Rc<RefCell<Option<(String, bool)>>>,
    focus: FocusHandle,
    dispatch: FocusHandle,
    cx: &App,
) -> impl IntoElement {
    let command = entry.command.clone();
    let local = entry.local;
    let line = entry.one_line();
    let summary = entry.summary(now);
    let id = SharedString::from(format!("history-entry:{command}"));
    let enter = EnterCommand {
        command: command.clone(),
        run: false,
    };
    let run = EnterCommand {
        command: command.clone(),
        run: true,
    };
    let tooltip = command_tooltip(&command, cx);
    let mono = cx.theme().mono_font_family.clone();
    h_flex()
        .id(id.clone())
        .test_support()
        .aria_label(format!("{line} · {summary}"))
        .gap_2()
        .py_2()
        .pl_3()
        .pr_2()
        .rounded(cx.theme().radius)
        .bg(cx.theme().tokens.group_box)
        .text_color(cx.theme().group_box_foreground)
        // A click puts it on the terminal's line; the border says it can.
        .border_1()
        .border_color(cx.theme().tokens.group_box)
        .hover({
            let border = cx.theme().border;
            move |style| style.border_color(border)
        })
        .cursor_pointer()
        .on_click({
            let dispatch = dispatch.clone();
            move |_, window, cx| dispatch.dispatch_action(&enter, window, cx)
        })
        // A right click puts the menu on this command. The menu's commands
        // are dispatched from what is focused, which may be nothing.
        .on_mouse_down(MouseButton::Right, {
            let command = command.clone();
            move |_, window, cx| {
                menu_hit.replace(Some((command.clone(), local)));
                focus.focus(window, cx);
            }
        })
        // The whole of a command too long for its line.
        .when_some(tooltip, |card, tooltip| card.tooltip(tooltip))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().truncate().font_family(mono).text_xs().child(line))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary),
                ),
        )
        .child(
            // As tall as the card's two lines allow: an easy target.
            Button::new(SharedString::from(format!("history-run:{command}")))
                .ghost()
                .icon(Icon::new(CatalogIcon::Play))
                .tooltip(t!("tools.run"))
                .accessibility_label(t!("tools.run"))
                .on_click(move |_, window, cx| {
                    // Not the card's click too, which would only put it on
                    // the line.
                    cx.stop_propagation();
                    dispatch.dispatch_action(&run, window, cx);
                }),
        )
}
