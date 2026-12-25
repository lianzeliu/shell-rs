//! Own the startup boundary: create the workspace, handing it the
//! single-instance listener and any links a second launch passed on.
use crate::instance::{InstanceServer, OpenLink};
use gpui_kit::*;

pub struct AppShell {
    content: AnyView,
}

impl AppShell {
    pub fn new(
        server: Option<InstanceServer>,
        factory: impl FnOnce(Option<InstanceServer>, Vec<OpenLink>, &mut Window, &mut App) -> AnyView
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pending_links = Vec::new();
        if let Some(server) = &server
            && let Some(links) = server.take_activation()
        {
            pending_links.extend(links);
        }
        Self {
            content: factory(server, pending_links, window, cx),
        }
    }
}

impl Render for AppShell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().relative().size_full().child(self.content.clone())
    }
}

/// A failed single-instance reservation must not open a second writable
/// workspace. Show the reason in the window rather than terminating abruptly.
pub struct StartupFailure {
    message: SharedString,
}

impl StartupFailure {
    pub fn new(error: &std::io::Error) -> Self {
        Self {
            message: crate::i18n::t!("workspace.start_failed", error = error),
        }
    }
}

impl Render for StartupFailure {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::component::{ActiveTheme as _, TitleBar, v_flex};
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new()
                    .on_close_window(|_, window, cx| crate::app::close_main_window(window, cx))
                    .child("ShellRS"),
            )
            .child(
                v_flex()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .p_6()
                    .child(div().max_w_96().text_sm().child(self.message.clone())),
            )
    }
}
