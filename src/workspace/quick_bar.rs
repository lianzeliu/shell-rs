//! 快捷命令栏: the snippet button bar under the terminal, WindTerm's
//! quick-command row. The buttons are 命令片段's snippets, in the list's
//! order; a click dispatches the same `EnterCommand` a snippet row does,
//! so it runs or only types as the snippet's 点击时自动执行 says, and a
//! full-screen program refuses it the same way. Right-click edits or
//! deletes through the same dialogs; the `+` at the end adds one.
//! A button is as wide as its label (only a very long one is cut,
//! with the whole name and command on hover), and dragging a button
//! beside another puts it there: the same move 命令片段's rows make,
//! so the order is the snippets' own and is kept.
//!
//! Its own switch （设置 › 终端 › 快捷命令栏）, apart from semantic
//! coloring and keyword highlighting. It shows only while a terminal
//! tab is in front. Buttons wrap onto as many rows as they need, up
//! to three; past that the bar scrolls vertically inside itself, so
//! its height — and the terminal's rows — change only when the row
//! count does, and the resize reaches the host as any other layout
//! change does.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    tooltip::Tooltip,
};
use gpui_kit::*;

use crate::app::{
    CatalogIcon, DeleteSnippet, EditSnippet, EnterCommand, MoveSnippetNode, NewSnippet,
};
use crate::host::{HostStore, SnippetDrop, SnippetId, SnippetNode};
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

/// What hovering a button says: its whole name and its whole
/// command, the name left out when it is the command.
fn button_tooltip(label: &str, command: &str) -> SharedString {
    let command = one_line(command);
    if label.is_empty() || label == command {
        SharedString::from(command)
    } else {
        SharedString::from(format!("{label} — {command}"))
    }
}

/// What follows the pointer while a button is dragged: its label.
#[derive(Clone)]
struct DraggedQuickSnippet {
    id: SnippetId,
    label: SharedString,
}

impl Render for DraggedQuickSnippet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .child(self.label.clone())
    }
}

/// Where a button being dragged would land, as the buttons under it
/// work it out while it moves. Held by the workspace, not made per
/// render: a render mid-drag would replace it and the drop would
/// find nothing.
pub(super) type QuickBarDrop = Rc<Cell<Option<(SnippetId, SnippetDrop)>>>;

/// The bar itself. `dispatch` is the workspace's focus handle, as the
/// title bar's buttons use, so every click lands on the workspace's
/// handlers even when nothing is focused.
pub(super) fn render_quick_bar(
    store: &HostStore,
    dispatch: &FocusHandle,
    drop_target: &QuickBarDrop,
    cx: &App,
) -> AnyElement {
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
        let drop_dispatch = dispatch.clone();
        let tooltip = button_tooltip(&label, &snippet.command);
        let (drop_for_move, drop_for_style, drop_for_drop, drop_for_down) = (
            drop_target.clone(),
            drop_target.clone(),
            drop_target.clone(),
            drop_target.clone(),
        );
        let hover = cx.theme().accent;
        // A div, not a Button: a Button swallows the press, so a drag
        // starting on it would never reach a wrapper. Styled as the
        // small outline button it replaces; right-click edits or
        // deletes through the snippet list's own dialogs.
        buttons.push(
            div()
                .id(("quick-snippet", id.0))
                .test_support()
                .aria_label(label.clone())
                .flex_shrink_0()
                .flex()
                .items_center()
                .h_6()
                .px_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .text_sm()
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    drop_for_down.set(None);
                })
                // A press that moved was a drag, not a click: letting
                // go must not also run the command.
                .on_click(move |event, window, cx| {
                    let flicked = match event {
                        ClickEvent::Mouse(click) => {
                            (click.up.position - click.down.position).magnitude() > 2.
                        }
                        _ => false,
                    };
                    if !flicked {
                        dispatch.dispatch_action(&click, window, cx);
                    }
                })
                .on_drag(
                    DraggedQuickSnippet {
                        id,
                        label: label.clone(),
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
                .on_drag_move(move |event: &DragMoveEvent<DraggedQuickSnippet>, _, cx| {
                    if !event.bounds.contains(&event.event.position) || event.drag(cx).id == id {
                        return;
                    }
                    let relative =
                        (event.event.position.x - event.bounds.left()) / event.bounds.size.width;
                    let destination = if relative < 0.5 {
                        SnippetDrop::Before(SnippetNode::Snippet(id))
                    } else {
                        SnippetDrop::After(SnippetNode::Snippet(id))
                    };
                    drop_for_move.set(Some((id, destination)));
                })
                .drag_over::<DraggedQuickSnippet>(move |style, drag, _, cx| {
                    if drag.id == id {
                        return style;
                    }
                    match drop_for_style.get() {
                        Some((target, SnippetDrop::Before(_))) if target == id => {
                            style.border_l_2().border_color(cx.theme().primary)
                        }
                        Some((target, SnippetDrop::After(_))) if target == id => {
                            style.border_r_2().border_color(cx.theme().primary)
                        }
                        _ => style,
                    }
                })
                .on_drop(move |drag: &DraggedQuickSnippet, window, cx| {
                    if let Some((target, destination)) = drop_for_drop.get()
                        && target == id
                        && drag.id != id
                    {
                        drop_dispatch.dispatch_action(
                            &MoveSnippetNode {
                                source: SnippetNode::Snippet(drag.id),
                                destination,
                            },
                            window,
                            cx,
                        );
                    }
                    drop_for_drop.set(None);
                    cx.stop_propagation();
                })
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
                // As wide as the label: only a very long one is cut,
                // and the tooltip above still says it whole.
                .child(div().max_w(rems(32.)).truncate().child(label))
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
    use super::{button_label, button_tooltip, quick_bar_visible};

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

    #[test]
    fn hovering_says_the_whole_name_and_command() {
        assert_eq!(
            button_tooltip("重启 mosdns", "/etc/init.d/mosdns restart"),
            "重启 mosdns — /etc/init.d/mosdns restart"
        );
        assert_eq!(button_tooltip("iperf3 -s", "iperf3 -s"), "iperf3 -s");
    }
}
