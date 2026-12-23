//! The workspace's part in editing files: opening an editor window for a
//! file an SFTP tab read, bringing the one already open forward instead of
//! a second, closing them, and what has to be asked first when changes
//! would be lost.

use std::rc::Rc;

use gpui_kit::component::{Root, TitleBar, WindowExt as _, notification::Notification};
use gpui_kit::*;

use super::Workspace;
use super::closing::Ask;
use crate::analytics::Counter;
use crate::app::{CenterTab, CloseEditor, EditorAction, EditorCommand, EditorShortcut};
use crate::editor::{EditorId, EditorKey, EditorPanel, EditorPanelEvent, EditorSource};
use crate::explorer::{ExplorerId, FileLocation};
use crate::i18n::{t, tn};
use crate::sftp::TextFile;
use crate::shared::confirm_danger;

impl Workspace {
    /// The editor of one window, for tests.
    pub fn editor(&self, id: EditorId) -> Option<&Entity<EditorPanel>> {
        self.editors.get(&id)
    }

    /// The window an editor shows in, for tests.
    pub fn editor_window(&self, id: EditorId) -> Option<WindowHandle<Root>> {
        self.editor_windows.get(&id).copied()
    }

    /// The editor already open for a file of an SFTP tab's host.
    pub(super) fn editor_for_location(
        &self,
        explorer: ExplorerId,
        location: &FileLocation,
        cx: &App,
    ) -> Option<Entity<EditorPanel>> {
        let key = match location {
            FileLocation::Remote(path) => EditorKey::Remote(
                self.explorers.get(&explorer)?.read(cx).host_id(),
                path.clone(),
            ),
            FileLocation::Local(path) => EditorKey::Local(path.clone()),
        };
        self.editors
            .values()
            .find(|editor| editor.read(cx).key() == key)
            .cloned()
    }

    /// Bring an editor's window to the front, with focus in its text.
    /// `false` when its window is gone (the app locked since), so the
    /// caller can open it again.
    pub(super) fn show_editor(
        &mut self,
        editor: &Entity<EditorPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = editor.read(cx).id();
        let Some(handle) = self.editor_windows.get(&id).copied() else {
            return false;
        };
        // Asked from inside that very window — the system's close (the
        // × on Windows, Alt+F4) reaches `on_close_editor` through
        // `on_window_should_close`, while the window is taken out of
        // the app for its update, so `handle.update` on it fails. That
        // failure is not the window being gone: treating it as gone
        // unregistered the window and opened a second one for the
        // same editor, the question went to the new window, and
        // saving or discarding closed that one, leaving the first
        // open with no record to close it through.
        if handle.window_id() == window.window_handle().window_id() {
            window.activate_window();
            let focus = editor.read(cx).state().read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            return true;
        }
        let editor = editor.clone();
        let shown = handle
            .update(cx, |_, window, cx| {
                window.activate_window();
                let focus = editor.read(cx).state().read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            })
            .is_ok();
        if !shown {
            self.editor_windows.remove(&id);
            self.open_editor_window(editor, window, cx);
        }
        true
    }

    /// A new editor window for a file an SFTP tab has read, or the one
    /// already open for it (it was opened again while being read).
    pub(super) fn open_editor(
        &mut self,
        explorer: ExplorerId,
        location: FileLocation,
        file: Rc<TextFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor_for_location(explorer, &location, cx) {
            self.show_editor(&editor, window, cx);
            return;
        }
        if crate::app_lock::is_locked(cx) {
            return;
        }
        let Some(panel) = self.explorers.get(&explorer) else {
            return;
        };
        self.count(if location.is_remote() {
            Counter::EditorRemote
        } else {
            Counter::EditorLocal
        });
        let source = match &location {
            FileLocation::Remote(_) => EditorSource::Remote {
                explorer: panel.downgrade(),
                explorer_id: explorer,
                host: Box::new(panel.read(cx).host().clone()),
            },
            FileLocation::Local(_) => EditorSource::Local {
                provider: self.local_directory_provider.clone(),
            },
        };
        self.create_editor(source, location, file, window, cx);
    }

    pub(super) fn create_editor(
        &mut self,
        source: EditorSource,
        location: FileLocation,
        file: Rc<TextFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = Rc::try_unwrap(file).unwrap_or_else(|file| (*file).clone());
        let id = EditorId(self.next_editor_id);
        self.next_editor_id += 1;
        let editor = cx.new(|cx| EditorPanel::new(id, source, location, file, window, cx));
        let subscription = cx.subscribe_in(&editor, window, Self::on_editor_event);
        self._subscriptions.push(subscription);
        self.editors.insert(id, editor.clone());
        self.open_editor_window(editor, window, cx);
    }

    /// Show an editor in its own window, as settings show in theirs:
    /// frameless, titled with the file name, closing through the same
    /// question as the × would ask. One window per editor; a file opened
    /// again brings its window forward (see `show_editor`).
    pub(super) fn open_editor_window(
        &mut self,
        editor: Entity<EditorPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = editor.read(cx).id();
        if self.editor_windows.contains_key(&id) {
            self.show_editor(&editor, window, cx);
            return;
        }
        // Window geometry is a platform boundary; `px` is the API's unit.
        // Centered on the main window, cascading a little per editor.
        let size = gpui_kit::size(px(920.), px(640.));
        let step = px(28. * (self.editor_windows.len() % 6) as f32);
        let origin =
            window.bounds().center() - point(size.width / 2., size.height / 2.) + point(step, step);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })),
            display_id: window.display(cx).map(|display| display.id()),
            window_min_size: Some(gpui_kit::size(px(560.), px(400.))),
            app_id: Some(crate::app::DESKTOP_APP_ID.into()),
            window_decorations: crate::app::SystemTitleBar::get(cx).decorations(),
            ..TitleBar::window_options()
        };
        let workspace = cx.weak_entity();
        let editor_in_window = editor.clone();
        let opened = cx.open_window(options, |window, cx| {
            let editor = editor_in_window;
            window.set_window_title(&editor.read(cx).name());
            // The system's close (the × on Windows, Alt+F4) asks about
            // changes first, as the title bar's own close does on Linux.
            let workspace = workspace.clone();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = workspace.update(cx, |this, cx| {
                    this.on_close_editor(&CloseEditor(id), window, cx)
                });
                false
            });
            window.activate_window();
            let focus = editor.read(cx).state().read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.new(|cx| Root::new(editor, window, cx))
        });
        match opened {
            Ok(handle) => {
                editor.update(cx, |editor, _| editor.set_window_id(handle.window_id()));
                self.editor_windows.insert(id, handle);
            }
            Err(error) => {
                self.editors.remove(&id);
                window.push_notification(Notification::error(error.to_string()), cx);
            }
        }
    }

    /// Close every editor window without losing the editors: the app is
    /// locking, as it closes the settings window. Unlocking opens them
    /// again (see `reopen_editor_windows`).
    pub(super) fn close_editor_windows(&mut self, cx: &mut Context<Self>) {
        for (_, handle) in self.editor_windows.drain() {
            // Deferred like `remove_editor`: the lock may be asked from
            // inside one of these windows, which is then taken out of
            // the app and cannot be updated until it is back.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    /// Open the editor windows again after unlocking.
    pub(super) fn reopen_editor_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.editors.values().cloned().collect();
        for editor in editors {
            self.open_editor_window(editor, window, cx);
        }
    }

    fn on_editor_event(
        &mut self,
        editor: &Entity<EditorPanel>,
        event: &EditorPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorPanelEvent::Changed(_) => cx.notify(),
            // The panes that show the file's folder show its new size and
            // time: for a remote file the SFTP tabs of its host, for a
            // local one every SFTP tab.
            EditorPanelEvent::Saved(_) => {
                let (location, host) = {
                    let editor = editor.read(cx);
                    (editor.location().clone(), editor.host_id())
                };
                let explorers: Vec<_> = self
                    .explorers
                    .values()
                    .filter(|panel| host.is_none_or(|host| panel.read(cx).host_id() == host))
                    .cloned()
                    .collect();
                for panel in explorers {
                    panel.update(cx, |panel, cx| {
                        panel.reload_if_showing(&location, window, cx)
                    });
                }
            }
            EditorPanelEvent::CloseRequested(id) => self.remove_editor(*id, window, cx),
        }
    }

    pub(super) fn on_close_editor(
        &mut self,
        action: &CloseEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editors.get(&action.0).cloned() else {
            return;
        };
        if editor.read(cx).is_dirty() {
            self.show_editor(&editor, window, cx);
            // The question belongs to the editor's window, wherever the
            // close was asked from.
            match self.editor_windows.get(&action.0).copied() {
                Some(handle) if handle.window_id() != window.window_handle().window_id() => {
                    // Deferred: `handle.update` runs inside that window's
                    // Root update, and opening the dialog reads the Root.
                    let _ = handle.update(cx, |_, window, cx| {
                        let editor = editor.clone();
                        window.defer(cx, move |window, cx| {
                            editor.update(cx, |editor, cx| editor.confirm_close(window, cx));
                            window.refresh();
                        });
                    });
                }
                _ => editor.update(cx, |editor, cx| editor.confirm_close(window, cx)),
            }
        } else {
            self.remove_editor(action.0, window, cx);
        }
    }

    pub(super) fn on_editor_action(
        &mut self,
        action: &EditorAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action.command() == EditorCommand::Close {
            self.on_close_editor(&CloseEditor(action.editor()), window, cx);
        } else if action.command() == EditorCommand::CloseConfirmed {
            self.remove_editor(action.editor(), window, cx);
        } else if let Some(editor) = self.editors.get(&action.editor()).cloned() {
            editor.update(cx, |editor, cx| {
                editor.execute(action.command(), window, cx)
            });
        }
    }

    pub(super) fn on_editor_shortcut(
        &mut self,
        action: &EditorShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self
            .editors
            .values()
            .find(|editor| editor.read(cx).contains_focus(window, cx))
            .cloned();
        if let Some(editor) = focused {
            if action.0 == EditorCommand::Close {
                let id = editor.read(cx).id();
                self.on_close_editor(&CloseEditor(id), window, cx);
            } else {
                editor.update(cx, |editor, cx| editor.execute(action.0, window, cx));
            }
        }
    }

    /// Close an editor and its window without asking.
    pub(super) fn remove_editor(
        &mut self,
        id: EditorId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editors.remove(&id);
        if let Some(handle) = self.editor_windows.remove(&id) {
            // Deferred, always: a close asked from inside the editor
            // window (its ×, Esc, the 放弃修改/保存 buttons, a save
            // finishing there) reaches here while that window is taken
            // out of the app for its update, so `handle.update` on it
            // fails with "window not found" and the window would stay
            // open with no editor registered to close it through. At
            // the end of the effect cycle the window is back, and
            // removing it works whoever asked.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        cx.notify();
    }

    /// The editors of remote files read and written through an SFTP tab.
    pub(super) fn editors_of(&self, explorer: ExplorerId, cx: &App) -> Vec<EditorId> {
        self.editors
            .iter()
            .filter(|(_, editor)| editor.read(cx).explorer_id() == Some(explorer))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The names of the files with changes not saved yet, among `editors`.
    pub(super) fn unsaved_files(&self, editors: &[EditorId], cx: &App) -> Vec<String> {
        let mut names: Vec<String> = editors
            .iter()
            .filter_map(|id| self.editors.get(id))
            .filter(|editor| editor.read(cx).is_dirty())
            .map(|editor| editor.read(cx).name())
            .collect();
        names.sort();
        names
    }

    /// Every editor with changes not saved yet, and every remote file
    /// open with a program here whose save is not on the server yet.
    pub(super) fn all_unsaved_files(&self, cx: &App) -> Vec<String> {
        let ids: Vec<EditorId> = self.editors.keys().copied().collect();
        let explorers: Vec<ExplorerId> = self.explorers.keys().copied().collect();
        let mut names = self.unsaved_files(&ids, cx);
        names.extend(self.unsent_copies(&explorers, cx));
        names.sort();
        names
    }

    /// The remote files these SFTP tabs or terminals' 文件 opened with
    /// programs here whose saves are not on the server yet: closing them
    /// loses those, as it loses an editor's unsaved changes.
    pub(super) fn unsent_copies(&self, explorers: &[ExplorerId], cx: &App) -> Vec<String> {
        explorers
            .iter()
            .filter_map(|id| self.explorers.get(id))
            .flat_map(|panel| panel.read(cx).unsent_copies())
            .collect()
    }

    /// Close several center tabs of one batch (关闭其他, 关闭全部…). Editors
    /// with changes, theirs or those of SFTP tabs and terminals' 文件 in the
    /// batch, are asked about once for all, not one dialog each; so are the
    /// terminals and SFTP tabs themselves (关闭标签前确认).
    pub(super) fn close_center_tabs(
        &mut self,
        tabs: Vec<CenterTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut editors = Vec::new();
        let mut explorers = Vec::new();
        for tab in &tabs {
            match tab {
                CenterTab::Explorer(id) => {
                    editors.extend(self.editors_of(*id, cx));
                    explorers.push(*id);
                }
                // A terminal's 文件 and the files it opened close with it.
                CenterTab::Terminal(id) => {
                    if let Some(&sidebar) = self.file_sidebars.get(id) {
                        editors.extend(self.editors_of(sidebar, cx));
                        explorers.push(sidebar);
                    }
                }
                _ => {}
            }
        }
        let mut unsaved = self.unsaved_files(&editors, cx);
        unsaved.extend(self.unsent_copies(&explorers, cx));
        unsaved.sort();
        let confirms = tabs.iter().any(|tab| self.confirms_closing(*tab, cx));
        // One tab asks for itself, by its name.
        if unsaved.is_empty() && (!confirms || tabs.len() == 1) {
            for tab in tabs {
                self.close_center_tab(tab, Ask::Everything, window, cx);
            }
            return;
        }
        let (note, verb, ask) = if unsaved.is_empty() {
            let ends_sessions = tabs.iter().any(|tab| self.has_session(*tab, cx));
            (
                ends_sessions.then(|| t!("workspace.close_tab.tabs_note")),
                t!("common.close"),
                Ask::Losses,
            )
        } else {
            (
                Some(t!(
                    "workspace.unsaved.close_tabs",
                    files = describe_files(&unsaved)
                )),
                t!("workspace.unsaved.discard_and_close"),
                Ask::Transfers,
            )
        };
        let this = cx.weak_entity();
        confirm_danger(
            tn!("workspace.unsaved.close_tabs_title", tabs.len()),
            note,
            verb,
            Rc::new(move |window, cx| {
                let tabs = tabs.clone();
                let _ = this.update(cx, |this, cx| {
                    for tab in tabs {
                        this.close_center_tab(tab, ask, window, cx);
                    }
                });
            }),
            window,
            cx,
        );
    }
}

/// 「“a.conf”」, 「“a.conf”和“b.conf”」, 「“a.conf”等 4 个文件」: the files
/// whose changes a close or a quit would lose.
pub(super) fn describe_files(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => t!("workspace.files.single", name = one).to_string(),
        [one, two] => t!("workspace.files.pair", first = one, second = two).to_string(),
        [one, ..] => t!("workspace.files.several", first = one, count = names.len()).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::describe_files;

    #[test]
    fn unsaved_files_are_named_while_they_are_few() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(describe_files(&names(&["a.conf"])), "“a.conf”");
        assert_eq!(
            describe_files(&names(&["a.conf", "b.yml"])),
            "“a.conf”和“b.yml”"
        );
        assert_eq!(
            describe_files(&names(&["a.conf", "b.yml", "c.sh"])),
            "“a.conf”等 3 个文件"
        );
    }
}
