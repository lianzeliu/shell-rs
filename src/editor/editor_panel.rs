use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Editor, EditorState, InputEvent, Position, Rope, RopeExt as _},
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{EditorId, EditorKey, cursor_label, format_label, indentation, language_for};
use crate::app::{CatalogIcon, EDITOR_CONTEXT, EditorCommand, EditorShortcut};
use crate::explorer::{ExplorerId, ExplorerPanel, FileLocation};
use crate::host::{Host, HostId};
use crate::i18n::t;
use crate::sftp::{
    FileStamp, ReadFailure, SaveFailure, SharedLocalDirectoryProvider, TextFile, TextFormat,
    describe_read_failure, read_local_text, write_local_text,
};
use crate::shared::{HostMark, confirm_danger, soft_tag};

/// Where an editor reads and writes its file. A remote file goes through
/// the SFTP tab that opened it, over that tab's connection; a local one
/// straight to the disk.
pub enum EditorSource {
    Remote {
        explorer: WeakEntity<ExplorerPanel>,
        explorer_id: ExplorerId,
        /// The host as the SFTP tab took it, which the tab shows.
        host: Box<Host>,
    },
    Local {
        provider: SharedLocalDirectoryProvider,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorPanelEvent {
    /// The cursor moved, or whether there are changes did.
    Changed(EditorId),
    /// The file was written; panes showing its folder read it again.
    Saved(EditorId),
    /// A save asked to close the tab after it is done, and it is.
    CloseRequested(EditorId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Saving,
    Reloading,
}

/// An editor window that edits one text file.
pub struct EditorPanel {
    id: EditorId,
    source: EditorSource,
    location: FileLocation,
    state: Entity<EditorState>,
    /// The text as last read or saved, to tell whether there are changes.
    saved: Rope,
    format: TextFormat,
    /// What the file looked like when read or saved; `None` once a save
    /// broke off halfway, after which the file is no longer what was read.
    stamp: Option<FileStamp>,
    dirty: bool,
    phase: Phase,
    /// The window this editor shows in, once the workspace opens it:
    /// closing from inside it removes that window directly, whoever
    /// else has or has not kept a record of it.
    window_id: Option<WindowId>,
    /// Close the window once the save under way succeeds (保存 when closing).
    close_after_save: bool,
    cursor: Position,
    _task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EditorPanel {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: EditorId,
        source: EditorSource,
        location: FileLocation,
        file: TextFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let language = language_for(&location.path());
        let (text, format, stamp) = file.into_parts();
        let tab = indentation(language, &text);
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .tab_size(tab)
                .default_value(text)
        });
        let saved = state.read(cx).text().clone();
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_dirty(cx);
                }
            }),
            // The cursor moves without a change of text.
            cx.observe(&state, |this, state, cx| {
                let cursor = state.read(cx).cursor_position();
                if cursor != this.cursor {
                    this.cursor = cursor;
                    cx.emit(EditorPanelEvent::Changed(this.id));
                }
            }),
        ];
        Self {
            id,
            source,
            location,
            state,
            saved,
            format,
            stamp: Some(stamp),
            dirty: false,
            phase: Phase::Idle,
            window_id: None,
            close_after_save: false,
            cursor: Position::default(),
            _task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn id(&self) -> EditorId {
        self.id
    }
    /// The workspace opened (or reopened) this editor's window.
    pub fn set_window_id(&mut self, window_id: WindowId) {
        self.window_id = Some(window_id);
    }
    /// Close this editor: the workspace drops its record, and when the
    /// close is asked from inside the editor's own window — its ×,
    /// Esc, the 保存/放弃修改 buttons, a save finishing there — that
    /// window is removed here and now, not through the workspace's
    /// record of it. Asked from another window (the main one), only
    /// the event goes out and the workspace closes the window.
    fn close_window(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorPanelEvent::CloseRequested(self.id));
        if self.window_id == Some(window.window_handle().window_id()) {
            window.remove_window();
        }
    }
    /// The file this window edits, to find it when the file is opened again.
    pub fn key(&self) -> EditorKey {
        match (&self.source, &self.location) {
            (EditorSource::Remote { host, .. }, FileLocation::Remote(path)) => {
                EditorKey::Remote(host.id, path.clone())
            }
            _ => EditorKey::Local(PathBuf::from(self.location.path())),
        }
    }
    pub fn location(&self) -> &FileLocation {
        &self.location
    }
    pub fn name(&self) -> String {
        self.location.name()
    }
    /// The SFTP tab a remote file is read and written through.
    pub fn explorer_id(&self) -> Option<ExplorerId> {
        match &self.source {
            EditorSource::Remote { explorer_id, .. } => Some(*explorer_id),
            EditorSource::Local { .. } => None,
        }
    }
    pub fn host_id(&self) -> Option<HostId> {
        match &self.source {
            EditorSource::Remote { host, .. } => Some(host.id),
            EditorSource::Local { .. } => None,
        }
    }
    /// There are changes not saved yet.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
    pub fn state(&self) -> &Entity<EditorState> {
        &self.state
    }
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.state
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    }
    /// 「行 12，列 5」 for the window's status line.
    pub fn cursor_label(&self) -> String {
        cursor_label(self.cursor.line, self.cursor.character)
    }
    /// 「UTF-8 · LF」 for the window's status line.
    pub fn format_label(&self) -> String {
        format_label(self.format)
    }

    pub fn execute(&mut self, command: EditorCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            EditorCommand::Save => self.save(false, window, cx),
            EditorCommand::Overwrite { close } => {
                self.close_after_save = close;
                self.save(true, window, cx);
            }
            EditorCommand::SaveAndClose => {
                if self.dirty {
                    self.close_after_save = true;
                    self.save(false, window, cx);
                } else {
                    self.close_window(window, cx);
                }
            }
            EditorCommand::Reload => {
                if self.dirty {
                    let editor = cx.weak_entity();
                    confirm_danger(
                        t!("editor.reload.title", name = self.name()),
                        Some(t!("editor.reload.description")),
                        t!("editor.command.reload"),
                        std::rc::Rc::new(move |window, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                editor.execute(EditorCommand::ReloadConfirmed, window, cx)
                            });
                        }),
                        window,
                        cx,
                    );
                } else {
                    self.reload(window, cx);
                }
            }
            EditorCommand::ReloadConfirmed => self.reload(window, cx),
            EditorCommand::Close => {
                if self.dirty {
                    self.confirm_close(window, cx);
                } else {
                    self.close_window(window, cx);
                }
            }
            EditorCommand::CloseConfirmed => {
                self.close_window(window, cx);
            }
            EditorCommand::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.location.path()))
            }
        }
    }

    fn update_dirty(&mut self, cx: &mut Context<Self>) {
        let dirty = {
            let text = self.state.read(cx).text();
            text.len() != self.saved.len() || *text != self.saved
        };
        if dirty != self.dirty {
            self.dirty = dirty;
            cx.emit(EditorPanelEvent::Changed(self.id));
            cx.notify();
        }
    }

    /// Write the text back; `overwrite` skips the check that nobody changed
    /// the file since.
    fn save(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle || !self.dirty && !overwrite {
            if self.close_after_save && !self.dirty {
                self.close_after_save = false;
                self.close_window(window, cx);
            }
            return;
        }
        // Typing goes on while the file is written; what is saved is this.
        let snapshot = self.state.read(cx).text().clone();
        let bytes = match self.format.encode(&snapshot.to_string()) {
            Ok(bytes) => bytes,
            // An emoji typed into a GBK file: nothing is written.
            Err(unencodable) => {
                self.close_after_save = false;
                window.push_notification(
                    Notification::error(t!(
                        "editor.save.unencodable",
                        encoding = unencodable.encoding_name(),
                        character = unencodable.character()
                    ))
                    .title(t!("editor.save.failed", name = self.name())),
                    cx,
                );
                return;
            }
        };
        let expected = if overwrite { None } else { self.stamp };
        let write = match &self.source {
            EditorSource::Remote { explorer, .. } => {
                let FileLocation::Remote(path) = &self.location else {
                    return;
                };
                let Some(explorer) = explorer.upgrade() else {
                    self.close_after_save = false;
                    return;
                };
                let path = path.clone();
                // `None`: not connected, and the SFTP tab said so.
                match explorer.update(cx, |explorer, cx| {
                    explorer.write_remote_file(path, bytes, expected, window, cx)
                }) {
                    Some(write) => write,
                    None => {
                        self.close_after_save = false;
                        return;
                    }
                }
            }
            EditorSource::Local { provider } => {
                let (provider, path) = (provider.clone(), PathBuf::from(self.location.path()));
                cx.background_spawn(async move {
                    write_local_text(provider.as_ref(), &path, &bytes, expected)
                })
            }
        };
        self.phase = Phase::Saving;
        cx.notify();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_save(snapshot, result, window, cx)
            });
        }));
    }

    fn finish_save(
        &mut self,
        snapshot: Rope,
        result: Result<FileStamp, SaveFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.phase = Phase::Idle;
        let close = std::mem::take(&mut self.close_after_save);
        let name = self.name();
        match result {
            Ok(stamp) => {
                self.stamp = Some(stamp);
                self.saved = snapshot;
                self.update_dirty(cx);
                cx.emit(EditorPanelEvent::Saved(self.id));
                if close && !self.dirty {
                    self.close_window(window, cx);
                }
            }
            Err(SaveFailure::Changed) => {
                let description = if self.location.is_remote() {
                    t!("editor.changed.remote")
                } else {
                    t!("editor.changed.local")
                };
                let editor = cx.weak_entity();
                confirm_danger(
                    t!("editor.changed.title", name = name),
                    Some(description),
                    t!("editor.changed.overwrite"),
                    std::rc::Rc::new(move |window, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            editor.execute(EditorCommand::Overwrite { close }, window, cx)
                        });
                    }),
                    window,
                    cx,
                );
            }
            Err(SaveFailure::Interrupted(message)) => {
                // What is on disk is neither what was read nor what was meant.
                self.stamp = None;
                window.push_notification(
                    Notification::error(t!("editor.save.interrupted", message = message))
                        .title(t!("editor.save.interrupted_title", name = name)),
                    cx,
                );
            }
            Err(SaveFailure::Failed(message)) => window.push_notification(
                Notification::error(message).title(t!("editor.save.failed", name = name)),
                cx,
            ),
        }
        cx.emit(EditorPanelEvent::Changed(self.id));
        cx.notify();
    }

    /// Read the file again, changes or not.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
            return;
        }
        let read = match &self.source {
            EditorSource::Remote { explorer, .. } => {
                let Some(explorer) = explorer.upgrade() else {
                    return;
                };
                let location = self.location.clone();
                match explorer.update(cx, |explorer, cx| explorer.read_file(&location, window, cx))
                {
                    Some(read) => read,
                    None => return,
                }
            }
            EditorSource::Local { provider } => {
                let (provider, path) = (provider.clone(), PathBuf::from(self.location.path()));
                cx.background_spawn(async move { read_local_text(provider.as_ref(), &path) })
            }
        };
        self.phase = Phase::Reloading;
        cx.notify();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_reload(result, window, cx)
            });
        }));
    }

    fn finish_reload(
        &mut self,
        result: Result<TextFile, ReadFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.phase = Phase::Idle;
        match result {
            Ok(file) => {
                let (text, format, stamp) = file.into_parts();
                let line = self.cursor.line;
                self.state.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                    // Back to the line the cursor was on, as near as the
                    // new text allows.
                    let last = state.text().lines_len().saturating_sub(1) as u32;
                    state.set_cursor_position(Position::new(line.min(last), 0), window, cx);
                });
                self.saved = self.state.read(cx).text().clone();
                self.format = format;
                self.stamp = Some(stamp);
                self.update_dirty(cx);
            }
            Err(failure) => window.push_notification(
                Notification::error(describe_read_failure(&failure))
                    .title(t!("editor.reload.failed", name = self.name())),
                cx,
            ),
        }
        cx.emit(EditorPanelEvent::Changed(self.id));
        cx.notify();
    }

    /// Ask what to do with the changes before the window closes: save
    /// them, throw them away, or keep the window.
    pub fn confirm_close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name();
        let editor = cx.weak_entity();
        let focus = self.state.read(cx).focus_handle(cx);
        // Enter runs the focused button, not 保存 by default.
        let cancel_focus = cx.focus_handle();
        let discard_focus = cx.focus_handle();
        let decided = std::rc::Rc::new(std::cell::Cell::new(false));
        crate::shared::open_centered_dialog(window, cx, move |dialog, _, _| {
            dialog
                .title(t!("editor.close.title", name = name))
                .overlay_closable(false)
                .child(div().text_sm().child(t!("editor.close.description")))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("editor-close-cancel")
                                .label(t!("common.cancel"))
                                .track_focus(&cancel_focus)
                                .on_click({
                                    let decided = decided.clone();
                                    move |_, window, cx| {
                                        decided.set(true);
                                        window.close_dialog(cx);
                                    }
                                }),
                        )
                        .child(
                            Button::new("editor-close-discard")
                                .danger()
                                .label(t!("editor.close.discard"))
                                .track_focus(&discard_focus)
                                .on_click({
                                    let (editor, decided) = (editor.clone(), decided.clone());
                                    move |_, window, cx| {
                                        if decided.replace(true) {
                                            return;
                                        }
                                        window.close_dialog(cx);
                                        let _ = editor.update(cx, |editor, cx| {
                                            editor.execute(
                                                EditorCommand::CloseConfirmed,
                                                window,
                                                cx,
                                            )
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("editor-close-save")
                                .primary()
                                .label(t!("common.save"))
                                .on_click({
                                    let (editor, decided) = (editor.clone(), decided.clone());
                                    move |_, window, cx| {
                                        if decided.replace(true) {
                                            return;
                                        }
                                        window.close_dialog(cx);
                                        let _ = editor.update(cx, |editor, cx| {
                                            editor.execute(EditorCommand::SaveAndClose, window, cx)
                                        });
                                    }
                                }),
                        ),
                )
                .on_ok({
                    let (editor, cancel_focus, discard_focus, decided) = (
                        editor.clone(),
                        cancel_focus.clone(),
                        discard_focus.clone(),
                        decided.clone(),
                    );
                    move |_, window, cx| {
                        if !decided.replace(true) {
                            let command = if discard_focus.is_focused(window) {
                                Some(EditorCommand::CloseConfirmed)
                            } else if cancel_focus.is_focused(window) {
                                None
                            } else {
                                Some(EditorCommand::SaveAndClose)
                            };
                            if let Some(command) = command {
                                let _ = editor
                                    .update(cx, |editor, cx| editor.execute(command, window, cx));
                            }
                        }
                        true
                    }
                })
                .on_close({
                    let focus = focus.clone();
                    move |_, window, cx| window.focus(&focus, cx)
                })
        });
    }

    fn display_path(&self) -> String {
        match &self.source {
            EditorSource::Remote { host, .. } => format!("{}:{}", host.name, self.location.path()),
            EditorSource::Local { .. } => self.location.path(),
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.id;
        let path: SharedString = self.display_path().into();
        let leading = match &self.source {
            EditorSource::Remote { host, .. } => HostMark::new(
                ("editor-host", id.0),
                host.name.clone(),
                host.address.clone(),
                host.os,
            )
            .small()
            .into_any_element(),
            EditorSource::Local { .. } => Icon::new(CatalogIcon::Laptop)
                .small()
                .text_color(cx.theme().muted_foreground)
                .into_any_element(),
        };
        let state = match self.phase {
            Phase::Saving => Some((t!("editor.state.saving"), cx.theme().muted_foreground)),
            Phase::Reloading => Some((t!("editor.state.reloading"), cx.theme().muted_foreground)),
            Phase::Idle if self.dirty => Some((t!("editor.state.modified"), cx.theme().warning)),
            Phase::Idle => None,
        };
        let editor = cx.weak_entity();
        let command = |command: EditorCommand| {
            let editor = editor.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = editor.update(cx, |editor, cx| editor.execute(command, window, cx));
            }
        };
        h_flex()
            .id(("editor-toolbar", id.0))
            .flex_shrink_0()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(leading)
            .child(
                div()
                    .id(("editor-path", id.0))
                    .test_support()
                    .aria_label(path.clone())
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(cx.theme().muted_foreground)
                    .tooltip({
                        let path = path.clone();
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                .build(window, cx)
                        }
                    })
                    .child(path),
            )
            .when_some(state, |row, (text, color)| {
                row.child(
                    div()
                        .id(("editor-state", id.0))
                        .test_support()
                        .aria_label(text.clone())
                        .flex_shrink_0()
                        .child(soft_tag(text, color)),
                )
            })
            .child(
                Button::new(("editor-reload", id.0))
                    .ghost()
                    .small()
                    .icon(Icon::new(CatalogIcon::RefreshCw))
                    .label(t!("editor.command.reload"))
                    .disabled(self.phase != Phase::Idle)
                    .on_click(command(EditorCommand::Reload)),
            )
            .child(
                Button::new(("editor-save", id.0))
                    .small()
                    .icon(Icon::new(CatalogIcon::Save))
                    .label(t!("common.save"))
                    .disabled(!self.dirty || self.phase != Phase::Idle)
                    .tooltip_with_action(
                        t!("common.save"),
                        &EditorShortcut(EditorCommand::Save),
                        Some(EDITOR_CONTEXT),
                    )
                    .on_click(command(EditorCommand::Save)),
            )
    }
}

impl EventEmitter<EditorPanelEvent> for EditorPanel {}

impl Focusable for EditorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle(cx)
    }
}

impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.id;
        let title: SharedString = if self.dirty {
            format!("● {}", self.name()).into()
        } else {
            self.name().into()
        };
        let editor = cx.weak_entity();
        v_flex()
            .id(("editor", id.0))
            .test_support()
            .key_context(EDITOR_CONTEXT)
            // The workspace handles editor commands, but it lives in the
            // main window: shortcuts pressed here (Esc, ⌘W, ⌘S) are
            // forwarded to it, deferred like button commands.
            .on_action(cx.listener(|this, action: &EditorShortcut, window, cx| {
                this.execute(action.0, window, cx)
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .border_1()
            .border_color(cx.theme().border)
            // Frameless window, like settings: its own title bar carries
            // drag, minimize, maximize and close. Closing asks about
            // changes first, through the workspace.
            .child(
                div().border_b_1().border_color(cx.theme().border).child(
                    TitleBar::new()
                        .on_close_window(move |_, window, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                editor.execute(EditorCommand::Close, window, cx)
                            });
                        })
                        .child(
                            div()
                                .id(("editor-title", id.0))
                                .test_support()
                                .aria_label(title.clone())
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        ),
                ),
            )
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .id(("editor-text", id.0))
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.state)
                            .bordered(false)
                            .rounded_none()
                            .h_full()
                            // The terminals' theme's text, on its background
                            // (issue #231); gpui-kit writes in the app's.
                            .when_some(
                                cx.theme().highlight_theme.style.editor_foreground,
                                |editor, color| editor.text_color(color),
                            )
                            .readonly(self.phase == Phase::Reloading)
                            .aria_label(t!("editor.text_label", name = self.name())),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_end()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        div()
                            .id("status-editor-cursor")
                            .test_support()
                            .aria_label(self.cursor_label())
                            .child(self.cursor_label()),
                    )
                    .child(
                        div()
                            .id("status-editor-format")
                            .test_support()
                            .aria_label(self.format_label())
                            .child(self.format_label()),
                    ),
            )
    }
}
