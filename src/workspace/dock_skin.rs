use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use crate::app::{CatalogIcon, ToggleTerminalBroadcast};
use crate::i18n::t;
use crate::shared::TabStrip;
use gpui_kit::base::{LogicalStyledExt as _, ResizeHandleContext, spring};
use gpui_kit::component::dock::{
    AnyDrag, BasePanelView, ClosePanel, DockArea, DockAreaRenderer, DockContext, DockPlacement,
    DockSkin, DragPanel, DropIndicator, NodeId, PanelHandle, PanelId, PanelState, TabGroupContext,
    TabGroupRenderer,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::DropdownMenu as _,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What the leading center tab bar shows ahead of its tabs: 命令广播's
/// switch. Renderers consume this value, never the Workspace
/// entity being rendered.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct TabBarControls {
    node: Option<NodeId>,
    enabled: bool,
    count: usize,
}

impl TabBarControls {
    fn controls(self, target: &FocusHandle, cx: &App) -> impl IntoElement {
        let broadcast = target.clone();
        let label = if !self.enabled {
            t!("workspace.broadcast.title")
        } else if self.count < 2 {
            t!("workspace.broadcast.choose")
        } else {
            t!("workspace.broadcast.active", count = self.count)
        };
        // Bordered like the tab bar's own prefix: the bar's bottom line runs
        // under it, and the first tab, drawn without a left border, is set
        // off from it.
        //
        // The button is the ⌄ tab list's size (`shared::tab_list`): a 24px
        // button with the title bar's 16px icon. The bar's own 12px was too
        // small for many to find 命令广播 at all.
        h_flex()
            .id("tab-bar-controls")
            .test_support()
            .flex_shrink_0()
            .self_stretch()
            .px_2()
            .gap_1()
            .border_b_1()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("toggle-terminal-broadcast")
                    .ghost()
                    .small()
                    // A child rather than `icon`, which the button sizes to
                    // its own size.
                    .child(Icon::new(CatalogIcon::Megaphone).size_4())
                    .size_6()
                    .px_0()
                    .selected(self.enabled)
                    .accessibility_label(label)
                    .tooltip(t!("workspace.broadcast.title"))
                    .on_click(move |_, window, cx| {
                        broadcast.dispatch_action(&ToggleTerminalBroadcast, window, cx)
                    }),
            )
    }
}

/// The workspace's dock appearance: gpui-kit's `DockSkin` for the area
/// frame, plus this module's own tab bars and a view that fills the center
/// while it holds no tab.
///
/// The tab bars are drawn here rather than by `DockSkin` because the skin's
/// 「…」 menu always carries a 放大 (zoom) entry — disabled on the panels
/// that refuse zoom, which is every panel in the fixed layout — and offers
/// no way to leave it out. The bars below follow gpui-component 0.12's
/// `TabGroupSkin` (Apache-2.0), minus zoom, the dock collapse buttons (no
/// dock here is collapsible) and the per-tab close button (the skin's is
/// hidden; tabs close through their own ×).
///
/// The dock draws nothing for an empty center and `DockAreaRenderer` has no
/// empty-center hook, so the placeholder rides on `center_frame`. It is drawn
/// deferred, above the empty layout the dock paints there, whenever the
/// workspace last said the center is empty (`set_center_empty`); the
/// workspace keeps that in step with `DockEvent::LayoutChanged`.
pub(super) struct WorkspaceDockSkin {
    skin: Rc<DockSkin>,
    /// The center's tab groups, which the workspace keeps in step with the
    /// layout (`set_center_groups`). Center groups always draw a tab bar;
    /// the sidebars keep their plain title.
    center_groups: Rc<RefCell<Vec<NodeId>>>,
    broadcast: Rc<Cell<TabBarControls>>,
    target: FocusHandle,
    area: WeakEntity<DockArea>,
    placeholder: AnyView,
    center_empty: Cell<bool>,
}

impl WorkspaceDockSkin {
    /// Build a `DockArea` wearing this skin, together with the handle its
    /// settings are changed through. `placeholder` is what the center shows
    /// while it is empty.
    pub(super) fn dock_area(
        id: &'static str,
        version: Option<usize>,
        placeholder: AnyView,
        target: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<DockArea>, Rc<Self>) {
        let mut skin = None;
        let area = cx.new(|cx| {
            let this = Rc::new(Self {
                skin: DockSkin::new(cx),
                center_groups: Rc::default(),
                broadcast: Rc::default(),
                target,
                area: cx.weak_entity(),
                placeholder,
                center_empty: Cell::new(false),
            });
            skin = Some(this.clone());
            DockArea::new(id, version, window, cx).with_renderer(this)
        });
        // The closure above runs before `cx.new` returns.
        let skin = skin.expect("the skin is built inside the constructor");
        (area, skin)
    }

    pub(super) fn is_center_empty(&self) -> bool {
        self.center_empty.get()
    }

    pub(super) fn set_broadcast(
        &self,
        node: Option<NodeId>,
        enabled: bool,
        count: usize,
        cx: &mut App,
    ) {
        let state = TabBarControls {
            node,
            enabled,
            count,
        };
        if self.broadcast.replace(state) != state {
            _ = self.area.update(cx, |_, cx| cx.notify());
        }
    }

    pub(super) fn set_center_groups(&self, groups: Vec<NodeId>, cx: &mut App) {
        if *self.center_groups.borrow() != groups {
            self.center_groups.replace(groups);
            _ = self.area.update(cx, |_, cx| cx.notify());
        }
    }

    /// Show (`true`) or hide the placeholder. The skin is not an entity, so
    /// it redraws the area itself when the value changes.
    pub(super) fn set_center_empty(&self, empty: bool, cx: &mut App) {
        if self.center_empty.replace(empty) != empty {
            _ = self.area.update(cx, |_, cx| cx.notify());
        }
    }
}

impl DockAreaRenderer for WorkspaceDockSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.skin.frame(window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.skin.split_frame(node, axis, window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.skin.render_split_handle(handle, window, cx)
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.skin.closed_dock_extent(placement)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.skin
            .center_frame(window, cx)
            .relative()
            .when(self.center_empty.get(), |frame| {
                // Deferred, so it paints after the empty layout's own
                // background, which the dock draws later in the same frame.
                frame.child(deferred(
                    div().absolute().inset_0().child(self.placeholder.clone()),
                ))
            })
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.skin.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.skin.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(WorkspaceTabBar {
            center_groups: self.center_groups.clone(),
            broadcast: self.broadcast.clone(),
            target: self.target.clone(),
            scroll_handle: ScrollHandle::default(),
            last_active_ix: Rc::new(Cell::new(None)),
        })
    }
}

/// A center tab bar, in a column as base lays the bars out, that a mouse
/// wheel scrolls sideways (#66).
///
/// The bar scrolls only along itself, dropping vertical deltas, while a
/// mouse wheel turns only vertically: tabs scrolled out of view could be
/// reached only with Shift held. A vertical turn is sent again as the
/// sideways one Shift makes. Only a wheel's, which comes in lines; a
/// trackpad swipes sideways itself.
fn wheel_scrolls_tabs(tabs: AnyElement) -> Div {
    v_flex()
        .on_scroll(|event, window, cx| {
            let ScrollDelta::Lines(lines) = event.delta else {
                return;
            };
            if lines.x != 0. || lines.y == 0. {
                return;
            }
            cx.stop_propagation();
            let sideways = ScrollEvent {
                delta: ScrollDelta::Lines(point(lines.y, 0.)),
                ..event.clone()
            };
            window.defer(cx, move |window, cx| {
                window.dispatch_event(sideways.to_platform_input(), cx);
            });
        })
        .child(tabs)
}

/// The size the styled drag preview occupies, reported to base so a drop
/// placeholder knows where to fly in from.
const DRAG_PREVIEW_SIZE: Size<Pixels> = size(px(96.), px(30.));

/// A panel's title, or its registered name when it reached base without
/// gpui-component's handle and so carries no presentation.
fn panel_title(panel: &Arc<dyn BasePanelView>, window: &mut Window, cx: &mut App) -> AnyElement {
    match PanelHandle::of(panel) {
        Some(handle) => handle.title(window, cx),
        None => SharedString::from(panel.panel_name(cx)).into_any_element(),
    }
}

/// The preview that follows the cursor while a panel is dragged: the
/// panel's title in a small card, as gpui-component's own preview draws it
/// (its struct's field is private, so the card is redrawn here).
struct DragPreview {
    panel: Arc<dyn BasePanelView>,
}

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("drag-panel")
            .cursor_grab()
            .py_1()
            .px_3()
            .w_24()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_color(cx.theme().tab_foreground)
            .bg(cx.theme().tokens.tab_active)
            .opacity(0.75)
            .child(panel_title(&self.panel, window, cx))
    }
}

/// The payload for dragging the tab at `ix` out of its group, or `None` when
/// this group must not be rearranged.
fn tab_drag(group: &TabGroupContext, ix: usize, cx: &App) -> Option<DragPanel> {
    group
        .is_draggable()
        .then(|| group.drag_panel(ix, cx))
        .flatten()
}

/// One tab group's bar: the center's tabs (with the permanent broadcast
/// toggle ahead of the leading strip) and the sidebars' plain titles.
///
/// Built per container, so the tab bar's scroll position belongs to the
/// group whose tabs it scrolls.
struct WorkspaceTabBar {
    center_groups: Rc<RefCell<Vec<NodeId>>>,
    broadcast: Rc<Cell<TabBarControls>>,
    target: FocusHandle,
    scroll_handle: ScrollHandle,
    /// The displayed tab the last frame drew, so a change scrolls the new
    /// tab into view.
    last_active_ix: Rc<Cell<Option<usize>>>,
}

impl WorkspaceTabBar {
    fn is_center(&self, group: &TabGroupContext) -> bool {
        self.center_groups.borrow().contains(&group.node())
    }

    /// The trailing controls: the panel's own buttons and, where the panel
    /// has menu entries of its own, the ellipsis menu holding them.
    fn render_toolbar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        if group.is_collapsed() {
            return div();
        }

        let handle = group.active_panel().and_then(PanelHandle::of);
        let buttons = handle.and_then(|handle| handle.toolbar_buttons(window, cx));
        // Only the center panels （终端 / SFTP) add entries to the menu; on
        // the sidebars it held nothing but the removed 放大 entry, so the
        // ellipsis goes with it rather than opening an empty menu.
        let menu = self.is_center(group).then(|| {
            let panel = handle.map(|handle| handle.panel());
            let closable = group.is_closable();
            Button::new("menu")
                .icon(IconName::Ellipsis)
                .xsmall()
                .ghost()
                .tab_stop(false)
                .dropdown_menu(move |menu, window, cx| {
                    menu.when_some(panel.clone(), |menu, panel| {
                        panel.dropdown_menu(menu, window, cx)
                    })
                    .when(closable, |menu| {
                        menu.separator()
                            .menu(t!("common.close"), Box::new(ClosePanel))
                    })
                })
                .anchor(Anchor::TopRight)
        });

        h_flex()
            .gap_1()
            .occlude()
            .when_some(buttons, |this, buttons| {
                this.children(
                    buttons
                        .into_iter()
                        .map(|button| button.xsmall().ghost().tab_stop(false)),
                )
            })
            .children(menu)
    }

    /// The one-panel title bar: no tabs, just the title and the controls.
    fn render_title(
        &self,
        group: &TabGroupContext,
        ix: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let panel = &group.panels()[ix];
        let handle = PanelHandle::of(panel);
        let title_style = handle.and_then(|handle| handle.title_style(cx));
        let drag = tab_drag(group, ix, cx);

        h_flex()
            .id("tab-title")
            .flex_row_dir(cx)
            .justify_between()
            .h(px(30.))
            .py_2()
            .ps(rems(0.75), cx)
            .pe(rems(0.5), cx)
            .when_some(title_style, |this, style| {
                this.bg(style.background).text_color(style.foreground)
            })
            .child(
                div()
                    .id("tab")
                    .flex_1()
                    .min_w_16()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(panel_title(panel, window, cx))
                    .when_some(drag, |this, drag| {
                        this.on_drag(drag, {
                            let panel = panel.clone();
                            move |drag, offset, _, cx| {
                                cx.stop_propagation();
                                drag.set_drag_offset(offset);
                                drag.set_preview_size(DRAG_PREVIEW_SIZE);
                                cx.new(|_| DragPreview {
                                    panel: panel.clone(),
                                })
                            }
                        })
                    }),
            )
            .children(handle.and_then(|handle| handle.title_suffix(window, cx)))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .ms(rems(0.25), cx)
                    .gap_1()
                    .child(self.render_toolbar(group, window, cx)),
            )
            // The title row stands in for the tab strip, so a tab dropped on
            // it joins the group, as it would on the group's content. Its
            // own panel dropped back is ignored by base.
            .when(group.is_droppable(), |this| {
                this.drag_over::<DragPanel>(|this, _, _, cx| this.bg(cx.theme().tokens.drop_target))
                    .on_drop({
                        let group = group.clone();
                        move |drag: &DragPanel, window, cx| {
                            group.drop_panel(drag.clone(), None, true, window, cx);
                        }
                    })
                    .drag_over::<AnyDrag>(|this, _, _, cx| this.bg(cx.theme().tokens.drop_target))
                    .on_drop({
                        let group = group.clone();
                        move |item: &AnyDrag, window, cx| {
                            group.drop_item(item.clone(), None, window, cx);
                        }
                    })
            })
            .into_any_element()
    }

    /// The full tab bar.
    fn render_tabs(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let collapsed = group.is_collapsed();
        let droppable = group.is_droppable();
        let tabs_count = group.panels().len();
        let active_ix = group.active_ix();
        let displayed = group.active_panel().map(|panel| panel.panel_id(cx));
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();
        let displayed_ix = displayed.and_then(|displayed| {
            group
                .panels()
                .iter()
                .position(|panel| panel.panel_id(cx) == displayed)
        });

        // Bring a newly displayed tab into view. The group owns selection
        // now, so the skin notices the change rather than being told about
        // it.
        if self.last_active_ix.replace(Some(active_ix)) != Some(active_ix)
            && let Some(visible_ix) = visible.iter().position(|ix| *ix == active_ix)
        {
            self.scroll_handle.scroll_to_item(visible_ix);
        }

        TabBar::new("tab-bar")
            .track_scroll(&self.scroll_handle)
            .children(
                visible
                    .into_iter()
                    .map(|ix| {
                        let panel = &group.panels()[ix];
                        let handle = PanelHandle::of(panel);
                        let drag = tab_drag(group, ix, cx);

                        Tab::new()
                            .map(|this| match handle.and_then(|handle| handle.tab_name(cx)) {
                                Some(tab_name) => this.child(tab_name),
                                None => this.child(panel_title(panel, window, cx)),
                            })
                            // A collapsed group shows no tab as active: the
                            // strip is a way back in, not a selection. The
                            // comparison is against the panel on screen, not
                            // the stored index: a hidden displayed tab falls
                            // back to the first visible one.
                            .selected(!collapsed && Some(ix) == displayed_ix)
                            .on_click({
                                let group = group.clone();
                                let last_active_ix = self.last_active_ix.clone();
                                move |_, window, cx| {
                                    // The tab bar reveals a clicked tab
                                    // itself, so the change must not snap
                                    // it into view.
                                    last_active_ix.set(Some(ix));
                                    group.select_tab(ix, window, cx);
                                }
                            })
                            // A collapsed group is a strip of tabs with no
                            // content, so there is nothing to rearrange in
                            // it.
                            .when(!collapsed, |this| {
                                this.when_some(drag, |this, drag| {
                                    this.on_drag(drag, {
                                        let panel = panel.clone();
                                        move |drag, offset, _, cx| {
                                            cx.stop_propagation();
                                            drag.set_drag_offset(offset);
                                            drag.set_preview_size(DRAG_PREVIEW_SIZE);
                                            cx.new(|_| DragPreview {
                                                panel: panel.clone(),
                                            })
                                        }
                                    })
                                })
                                .when(droppable, |this| {
                                    this.drag_over::<DragPanel>(|this, _, _, cx| {
                                        this.rounded_s(px(0.), cx)
                                            .border_s(px(2.), cx)
                                            .border_e(px(0.), cx)
                                            .border_color(cx.theme().drag_border)
                                    })
                                    .on_drop({
                                        let group = group.clone();
                                        move |drag: &DragPanel, window, cx| {
                                            group.drop_panel(
                                                drag.clone(),
                                                Some(ix),
                                                true,
                                                window,
                                                cx,
                                            );
                                        }
                                    })
                                    .drag_over::<AnyDrag>(|this, _, _, cx| {
                                        this.rounded_s(px(0.), cx)
                                            .border_s(px(2.), cx)
                                            .border_e(px(0.), cx)
                                            .border_color(cx.theme().drag_border)
                                    })
                                    .on_drop({
                                        let group = group.clone();
                                        move |item: &AnyDrag, window, cx| {
                                            group.drop_item(item.clone(), None, window, cx);
                                        }
                                    })
                                })
                            })
                    })
                    .collect::<Vec<_>>(),
            )
            .last_empty_space(
                // Empty space so a panel can be moved past the last tab.
                div()
                    .id("tab-bar-empty-space")
                    .h_full()
                    .flex_grow_1()
                    .min_w_16()
                    .when(droppable, |this| {
                        this.drag_over::<DragPanel>(|this, _, _, cx| {
                            this.bg(cx.theme().tokens.drop_target)
                        })
                        .on_drop({
                            let group = group.clone();
                            let node = group.node();
                            move |drag: &DragPanel, window, cx| {
                                // A panel dropped past its own last tab
                                // lands in the final slot; one from
                                // elsewhere is appended in the background.
                                let ix = (drag.source() == node).then(|| tabs_count - 1);
                                group.drop_panel(drag.clone(), ix, false, window, cx);
                            }
                        })
                        .drag_over::<AnyDrag>(|this, _, _, cx| {
                            this.bg(cx.theme().tokens.drop_target)
                        })
                        .on_drop({
                            let group = group.clone();
                            move |item: &AnyDrag, window, cx| {
                                group.drop_item(item.clone(), None, window, cx);
                            }
                        })
                    }),
            )
            .when(!collapsed, |this| {
                this.suffix(
                    h_flex()
                        .items_center()
                        .top_0()
                        .inset_e(px(0.), cx)
                        .border_s(px(1.), cx)
                        .border_b_1()
                        .h_full()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().tokens.tab_bar)
                        .px_2()
                        .gap_1()
                        .children(
                            group
                                .active_panel()
                                .and_then(PanelHandle::of)
                                .and_then(|handle| handle.title_suffix(window, cx)),
                        )
                        .child(self.render_toolbar(group, window, cx)),
                )
            })
            .into_any_element()
    }

    /// A center group's bar. Its tabs' controls list the ones that do not
    /// fit (#210), so they learn first which tabs share the bar.
    fn center_tabs(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let panels: Vec<PanelId> = group
            .panels()
            .iter()
            .map(|panel| panel.panel_id(cx))
            .collect();
        TabStrip::set_group(&panels, cx);
        self.render_tabs(group, window, cx)
    }
}

impl TabGroupRenderer for WorkspaceTabBar {
    fn frame(&self, group: &TabGroupContext, _: &mut Window, cx: &mut App) -> Stateful<Div> {
        // The column, the fill and the clip are base's, applied around
        // this. What is left is the background and the close action.
        div()
            .id("tab-panel")
            .bg(cx.theme().tokens.background)
            // A collapsed group is a strip of tabs with no content, and the
            // action acts on content.
            .when(!group.is_collapsed(), |this| {
                this.on_action({
                    let group = group.clone();
                    move |_: &ClosePanel, window, cx| {
                        let Some(panel) = group.active_panel() else {
                            return;
                        };
                        let panel = panel.panel_id(cx);
                        group.close(panel, window, cx);
                    }
                })
            })
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let padded = group.panels().len() > 1
            && group
                .active_panel()
                .and_then(PanelHandle::of)
                .is_none_or(|handle| handle.inner_padding(cx));

        // The fill and the collapsed-group exception are base's; the
        // padding is this skin's, and is the only reason this hook is
        // implemented.
        div().id("active-panel").when(padded, |this| this.pt_2())
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // 撰写窗格 draws its own title bar.
        if let [panel] = group.panels()
            && panel.panel_name(cx) == "ComposePane"
        {
            return Empty.into_any_element();
        }
        let state = self.broadcast.get();
        if state.node != Some(group.node()) {
            if self.is_center(group) {
                return wheel_scrolls_tabs(self.center_tabs(group, window, cx)).into_any_element();
            }
            let visible: Vec<usize> = group
                .panels()
                .iter()
                .enumerate()
                .filter(|(_, panel)| panel.visible(cx))
                .map(|(ix, _)| ix)
                .collect();
            return match visible.as_slice() {
                [] => Empty.into_any_element(),
                [ix] => {
                    // A panel that draws its own chrome declines the title
                    // bar.
                    let panel = &group.panels()[*ix];
                    if PanelHandle::of(panel).is_some_and(|handle| !handle.title_bar(cx)) {
                        return Empty.into_any_element();
                    }
                    self.render_title(group, *ix, window, cx)
                }
                _ => self.render_tabs(group, window, cx),
            };
        }
        let tabs = self.center_tabs(group, window, cx);
        h_flex()
            .w_full()
            .bg(cx.theme().tokens.tab_bar)
            .child(state.controls(&self.target, cx))
            // A column, as base lays out the other bars: in a block `div`
            // the bar's height is indefinite, so the toolbar box on its
            // right, `h_full`, shrinks to its buttons and its bottom border
            // sits above the bar's (#44).
            .child(
                wheel_scrolls_tabs(tabs)
                    .id("center-tab-bar")
                    .test_support()
                    .flex_1()
                    .min_w_0(),
            )
            .into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        if group.is_collapsed() {
            return Empty.into_any_element();
        }

        div()
            .id("tab-content")
            .overflow_y_scroll()
            .overflow_x_hidden()
            .flex_1()
            .child(panel.cached(StyleRefinement::default().absolute().size_full()))
            .into_any_element()
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        // The placeholder chases the drop it would land in. Its rect was
        // previously replayed from the drag source on every epoch, so
        // crossing several drop zones in one drag restarted the walk at
        // each one; the springs carry it through instead, and the element
        // no longer needs an outer frame to hold the destination while an
        // inner one walks to it.
        let id = "drop-placeholder";
        let placeholder_spring = cx.theme().motion_tokens().spring_move.with_epsilon(0.5);
        let left = spring(
            (id, "left"),
            indicator.to().origin().x,
            placeholder_spring,
            window,
            cx,
        );
        let top = spring(
            (id, "top"),
            indicator.to().origin().y,
            placeholder_spring,
            window,
            cx,
        );
        let width = spring(
            (id, "width"),
            indicator.to().size().width,
            placeholder_spring,
            window,
            cx,
        );
        let height = spring(
            (id, "height"),
            indicator.to().size().height,
            placeholder_spring,
            window,
            cx,
        );

        Some(
            div()
                .absolute()
                .bg(cx.theme().tokens.drop_target)
                .left(left)
                .top(top)
                .w(width)
                .h(height)
                .into_any_element(),
        )
    }
}
