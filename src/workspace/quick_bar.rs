//! 快捷命令栏: the snippet button bar under the terminal, WindTerm's
//! quick-command row. The buttons are 命令片段's snippets, in the list's
//! order; a click dispatches the same `EnterCommand` a snippet row does,
//! so it runs or only types as the snippet's 点击时自动执行 says, and a
//! full-screen program refuses it the same way. Right-click edits or
//! deletes through the same dialogs; the `+` at the end adds one.
//!
//! Its own switch （设置 › 终端 › 快捷命令栏）, apart from semantic
//! coloring and keyword highlighting. It shows only while a terminal
//! tab is in front. Buttons wrap onto as many rows as they need, up
//! to three; past that the bar scrolls vertically inside itself, so
//! its height — and the terminal's rows — change only when the row
//! count does, and the resize reaches the host as any other layout
//! change does.

use std::collections::HashSet;

use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::*;

use crate::app::{CatalogIcon, DeleteSnippet, EditSnippet, EnterCommand, NewSnippet};
use crate::host::HostStore;
use crate::i18n::t;
use crate::shared::one_line;
use crate::snippets::{SnippetRow, rows};

/// Whether the bar shows: switched on, and a terminal tab in front.
/// An SFTP, editor or settings tab never shows it, so a click can
/// never send a command from one.
pub(super) fn quick_bar_visible(enabled: bool, terminal_in_front: bool) -> bool {
    enabled && terminal_in_front
}

/// A button's label: the snippet's name, or its command on one line
/// when it has no name worth showing.
fn button_label(name: &str, command: &str) -> SharedString {
    let name = name.trim();
    if name.is_empty() {
        SharedString::from(one_line(command.trim_end_matches(['\n', '\r'])))
    } else {
        SharedString::from(name.to_owned())
    }
}

/// The bar itself. `dispatch` is the workspace's focus handle, as the
/// title bar's buttons use, so every click lands on the workspace's
/// handlers even when nothing is focused.
pub(super) fn render_quick_bar(store: &HostStore, dispatch: &FocusHandle, cx: &App) -> AnyElement {
    let order = rows(
        store.snippet_categories(),
        store.snippets(),
        "",
        &HashSet::new(),
    );
    let mut buttons: Vec<AnyElement> = Vec::new();
    for row in order {
        let SnippetRow::Snippet { id, .. } = row else {
            continue;
        };
        let Some(snippet) = store.snippet(id) else {
            continue;
        };
        let label = button_label(&snippet.name, &snippet.command);
        let click = EnterCommand {
            command: snippet.command.clone(),
            run: snippet.run_on_click,
        };
        let dispatch = dispatch.clone();
        let button = Button::new(("quick-snippet", id.0))
            .small()
            .outline()
            .tooltip(one_line(&snippet.command))
            .accessibility_label(label.clone())
            .child(div().max_w_40().truncate().child(label))
            .on_click(move |_, window, cx| {
                dispatch.dispatch_action(&click, window, cx);
            });
        // Right-click: the snippet list's own edit and delete, through
        // the same dialogs and confirmation.
        buttons.push(
            div()
                .id(("quick-snippet-menu", id.0))
                .flex_shrink_0()
                .context_menu(move |menu, _, _| {
                    menu.menu_with_icon(
                        t!("snippets.menu.edit"),
                        Icon::new(CatalogIcon::Pencil),
                        Box::new(EditSnippet(id)),
                    )
                    .menu_with_icon(
                        t!("snippets.menu.delete"),
                        Icon::new(CatalogIcon::Trash),
                        Box::new(DeleteSnippet(id)),
                    )
                })
                .child(button)
                .into_any_element(),
        );
    }
    let add_dispatch = dispatch.clone();
    buttons.push(
        Button::new("quick-snippet-add")
            .small()
            .ghost()
            .icon(Icon::new(IconName::Plus))
            .accessibility_label(t!("snippets.menu.new_snippet"))
            .tooltip(t!("snippets.menu.new_snippet"))
            .on_click(move |_, window, cx| {
                add_dispatch.dispatch_action(&NewSnippet, window, cx);
            })
            .into_any_element(),
    );
    // Wrap, don't scroll sideways: the bar is as tall as the rows the
    // buttons need (one row while they fit), capped at three rows of
    // small buttons (h_6 each, two gap_1 between them, py_1 around,
    // plus the top border) with the rest scrolling vertically inside
    // the bar. Without the border's share the third row lost a pixel.
    h_flex()
        .id("quick-command-bar")
        .test_support()
        .w_full()
        .max_h(rems(5.5625))
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_y_scroll()
        .children(buttons)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{button_label, quick_bar_visible};

    #[test]
    fn the_bar_shows_only_switched_on_with_a_terminal_in_front() {
        assert!(quick_bar_visible(true, true));
        assert!(!quick_bar_visible(true, false));
        assert!(!quick_bar_visible(false, true));
        assert!(!quick_bar_visible(false, false));
    }

    #[test]
    fn a_button_shows_the_name_or_the_command() {
        assert_eq!(
            button_label("重启服务", "/etc/init.d/app restart"),
            "重启服务"
        );
        assert_eq!(button_label("  ", "iperf3 -s\n"), "iperf3 -s");
    }
}
