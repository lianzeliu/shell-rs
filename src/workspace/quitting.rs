//! The quit guard: ⌘Q (and on Windows and Linux the window's close button)
//! asks first while any tab is open, the start page being all there is
//! otherwise (退出前确认, issue #152), and always when an editor has
//! changes not saved yet. On Windows the dialog also offers
//! 最小化到托盘: hide in the tray instead of quitting, sessions and
//! unsaved changes kept, whether or not 关闭窗口时最小化到托盘 is on.

use gpui_kit::component::dock::DockPlacement;
use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;

use super::editors::describe_files;
use super::workspace_view::Workspace;

impl Workspace {
    /// Hold the quit back (true) and ask, while tabs are open or changes
    /// would be lost; then, with something not synced yet, hold it back
    /// for a last round.
    pub(super) fn ask_before_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let unsaved = self.all_unsaved_files(cx);
        let tabs_open = !self.dock_area.read(cx).is_empty(DockPlacement::Center, cx);
        let confirm = self.settings().read(cx).settings().window.confirm_quit;
        if unsaved.is_empty() && !(confirm && tabs_open) {
            return self.sync_before_quit(cx);
        }
        // A hidden window (closed on macOS) would ask where nobody sees it.
        crate::app::bring_forward(window, cx);
        let (note, verb) = if unsaved.is_empty() {
            (t!("workspace.quit_note"), t!("workspace.quit"))
        } else {
            (
                t!("workspace.unsaved.quit", files = describe_files(&unsaved)),
                t!("workspace.unsaved.discard_and_quit"),
            )
        };
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t!("workspace.unsaved.quit_title"))
                .overlay_closable(false)
                .child(div().text_sm().child(note.clone()))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(t!("common.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        // Its own button, beside 取消 and 退出: hiding in
                        // the tray is neither. Settings and editor windows
                        // stay as they are, so nothing unsaved is lost.
                        .when(cfg!(windows), |footer| {
                            footer.child(
                                Button::new("minimize-to-tray")
                                    .label(t!("workspace.minimize_to_tray"))
                                    .on_click(|_, window, cx| {
                                        window.close_dialog(cx);
                                        #[cfg(windows)]
                                        crate::app::minimize_to_tray(window, cx);
                                    }),
                            )
                        })
                        .child(
                            Button::new("ok").danger().label(verb.clone()).on_click({
                                let this = this.clone();
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    // As without asking: a last round of
                                    // sync, then quit.
                                    let held = this
                                        .update(cx, |this, cx| this.sync_before_quit(cx))
                                        .unwrap_or(false);
                                    if !held {
                                        cx.quit();
                                    }
                                }
                            }),
                        ),
                )
        });
        true
    }
}
