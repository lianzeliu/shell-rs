use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    dock::{BasePanel, Panel, PanelEvent},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::layout::FileEmpty;
use crate::explorer::ExplorerPanel;
use crate::i18n::t;

/// The left dock's one panel: the files of the terminal in front, always
/// there. The workspace points it at that terminal's 文件 (the same
/// `ExplorerPanel` the right sidebar's 文件 tool used to show, one per
/// terminal, kept by the workspace) or says why there are none: no
/// terminal, not connected yet, or a terminal SFTP cannot go beside.
///
/// One panel whose contents swap, rather than a panel per terminal swapped
/// in the dock: swapping would take the displaced terminal's files out of
/// the dock (and the focus with it), and two panels in one tab group
/// always draw a tab bar. Each terminal's files stay alive in the
/// workspace while another's show, so each keeps its folder, selection
/// and scroll position, and switching back never shows another host's.
pub struct FileSidebar {
    files: Option<Entity<ExplorerPanel>>,
    /// Why there are no files, while `files` is `None`.
    empty: FileEmpty,
    /// Whose files these are, for the title: a host's address
    /// (its name when it has none).
    name: Option<SharedString>,
    /// Whether that host is connected, for the title's dot.
    connected: bool,
    focus_handle: FocusHandle,
}

impl FileSidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            files: None,
            empty: FileEmpty::NoSession,
            name: None,
            connected: false,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Show `files`, or the empty state `empty` names. A focus inside the
    /// files going away moves to the sidebar itself: left on an element
    /// no longer drawn, it would take every window-level shortcut's
    /// dispatch path with it.
    pub fn set_files(
        &mut self,
        files: Option<Entity<ExplorerPanel>>,
        empty: FileEmpty,
        name: Option<SharedString>,
        connected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files == files
            && self.empty == empty
            && self.name == name
            && self.connected == connected
        {
            return;
        }
        if self.files != files && self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        self.files = files;
        self.empty = empty;
        self.name = name;
        self.connected = connected;
        cx.notify();
    }

    /// Whose files these are, for the window title bar: with the center
    /// split, more than one terminal may show, and the files follow the
    /// one in front.
    pub fn host(&self) -> (Option<SharedString>, bool) {
        (self.name.clone(), self.connected)
    }
}

impl EventEmitter<PanelEvent> for FileSidebar {}

impl Focusable for FileSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for FileSidebar {
    fn panel_name(&self) -> &'static str {
        // The left dock's panel since before it held files; the name is a
        // persistence key and does not change with what it shows.
        "Sidebar"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for FileSidebar {
    /// No title row of its own: whose files these are sits in the window
    /// title bar after ShellRS, and the navigation row starts at the top.
    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (success, muted) = (theme.success, theme.muted_foreground);
        let connected = self.connected;
        h_flex()
            .id("file-sidebar-title")
            .test_support()
            .min_w_0()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("workspace.layout.files")),
            )
            .when_some(self.name.clone(), |title, name| {
                // The current host as plain text: a status dot and its
                // address, no capsule behind it.
                title.child(
                    h_flex()
                        .id("file-sidebar-host")
                        .test_support()
                        .aria_label(name.clone())
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .text_color(muted)
                        .child(
                            div()
                                .size_2()
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(if connected { success } else { muted }),
                        )
                        .child(div().min_w_0().truncate().child(name)),
                )
            })
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for FileSidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.files {
            Some(files) => files.clone().into_any_element(),
            None => {
                let text = match self.empty {
                    FileEmpty::NoSession => t!("workspace.layout.empty_no_session"),
                    FileEmpty::Connecting => t!("workspace.layout.empty_connecting"),
                    FileEmpty::NotConnected => t!("workspace.layout.empty_not_connected"),
                    FileEmpty::NonSsh => t!("workspace.layout.empty_non_ssh"),
                    FileEmpty::SftpTab => t!("workspace.layout.empty_sftp_tab"),
                };
                v_flex()
                    .id("file-sidebar-empty")
                    .test_support()
                    .aria_label(text.clone())
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_4()
                    .child(
                        Icon::new(IconName::Folder)
                            .large()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_center()
                            .text_color(cx.theme().muted_foreground)
                            .child(text),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .id("workspace-sidebar")
            .test_support()
            .aria_label(t!("workspace.layout.files"))
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(div().flex_1().min_h_0().child(content))
    }
}
