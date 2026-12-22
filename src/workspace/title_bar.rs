use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{
    CatalogIcon, NewTemporaryConnection, OpenSettings, QuickConnect, ShowUpdate, ToggleTheme,
};
use crate::i18n::t;
use crate::settings::{CompactMode, TitleBarButton, TitleBarButtons};
use crate::shared::tinted;
use crate::update::UpdateBadge;

/// The window chrome's rem, the title bar's and the right tool switch's,
/// whatever the user sets 界面字号 to: medium buttons of 32 pixels with
/// 16-pixel icons on every platform, small ones of 24 with 14-pixel icons in
/// 紧凑模式. Windows once had 28 and 14 to match its smaller default
/// 界面字号; since PR #182 it has macOS's, and 紧凑模式 for whoever finds them
/// large. The title bar is 34 pixels high, so a larger interface size drew
/// buttons taller than it; the window buttons on Windows and Linux are laid
/// out at this rem too. A size the rem API takes in pixels.
pub(super) const CHROME_REM: Pixels = px(16.);

/// The title bar's height in 紧凑模式, two pixels above and below its small
/// buttons; gpui-kit's own is 34.
const COMPACT_TITLE_BAR_HEIGHT: Pixels = px(28.);

/// Where macOS puts the window's buttons (close, minimise, zoom), 16 pixels
/// high: centred in the title bar, gpui-kit's (9, 9) in its 34 pixels, and
/// 6 down in 紧凑模式's 28. The window opens with it, and the workspace moves
/// them as 紧凑模式 is switched.
pub fn traffic_light_position(compact: bool) -> Point<Pixels> {
    if compact {
        point(px(9.), px(6.))
    } else {
        point(px(9.), px(9.))
    }
}

/// The custom title bar (issue #170). On the left the app name alone:
/// the lists, 状态 and the new local terminal that used to sit there
/// live in the right sidebar's 工具 page now. On the right the
/// connections that need no saved host, the update when one waits,
/// the theme and 设置. Every button dispatches an action on `target`
/// (the workspace's focus handle) so the workspace handles it even
/// when nothing is focused. Those 外观 → 标题栏功能 took out are left
/// out (issue #228); 设置 and the update always show.
///
/// The buttons keep their default, medium size, as the right sidebar's
/// tool switch does: small ones drew the icons too small. 紧凑模式, which the
/// user turns on, is the exception: a shorter bar of small buttons (PR
/// #182). The whole bar, the window buttons gpui-kit draws on Windows and
/// Linux included, is laid out at [`CHROME_REM`]: window chrome the same at
/// every 界面字号, as the bar's height is.
///
/// `update` is the newer ShellRS waiting to be installed, when there is one.
pub fn render_title_bar(
    update: Option<UpdateBadge>,
    target: &FocusHandle,
    cx: &App,
) -> impl IntoElement {
    let dark = cx.theme().is_dark();
    let compact = CompactMode::get(cx);
    let buttons = cx
        .try_global::<TitleBarButtons>()
        .cloned()
        .unwrap_or_default();
    let shows = |button| buttons.shows(button);
    let (quick, temporary, theme, show_update, settings) = (
        target.clone(),
        target.clone(),
        target.clone(),
        target.clone(),
        target.clone(),
    );
    // The title bar drags the window on mouse down; keep clicks on its
    // controls from starting a drag.
    let no_drag = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
    FixedRem::new(
        TitleBar::new()
            .when(compact, |bar| bar.h(COMPACT_TITLE_BAR_HEIGHT))
            .on_close_window(|_, window, cx| crate::app::close_main_window(window, cx))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("ShellRS"),
            )
            .child(
                h_flex()
                    .justify_end()
                    .when(compact, |flex| flex.px_1())
                    .when(!compact, |flex| flex.px_2())
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, no_drag)
                    .when(shows(TitleBarButton::QuickConnect), |bar| {
                        bar.child(
                            Button::new("title-quick-connect")
                                .when(compact, |button| button.small())
                                .ghost()
                                .icon(IconName::Search)
                                .tooltip(t!("workspace.title_bar.quick_connect"))
                                .accessibility_label(t!("workspace.title_bar.quick_connect"))
                                .on_click(move |_, window, cx| {
                                    quick.dispatch_action(&QuickConnect, window, cx)
                                }),
                        )
                    })
                    .when(shows(TitleBarButton::TemporaryConnection), |bar| {
                        // Saved hosts are made in the host list; up here is the
                        // quick way in, to a host that is not saved.
                        bar.child(
                            Button::new("temporary-connection")
                                .when(compact, |button| button.small())
                                .ghost()
                                .icon(CatalogIcon::Zap)
                                .accessibility_label(t!("workspace.title_bar.temporary_connection"))
                                .tooltip(t!("workspace.title_bar.temporary_connection_tooltip"))
                                .on_click(move |_, window, cx| {
                                    temporary.dispatch_action(&NewTemporaryConnection, window, cx)
                                }),
                        )
                    })
                    .children(update.map(|update| {
                        // The one coloured button up here, in the colour of
                        // what it says: the only sign that an update waits.
                        Button::new("update-available")
                            .when(compact, |button| button.small())
                            .custom(tinted(
                                if update.trouble {
                                    cx.theme().warning
                                } else {
                                    cx.theme().success
                                },
                                cx,
                            ))
                            .icon(CatalogIcon::CircleArrowUp)
                            .tooltip(update.label.clone())
                            .accessibility_label(update.label)
                            .on_click(move |_, window, cx| {
                                show_update.dispatch_action(&ShowUpdate, window, cx)
                            })
                    }))
                    .when(shows(TitleBarButton::Theme), |bar| {
                        bar.child(
                            Button::new("theme-toggle")
                                .when(compact, |button| button.small())
                                .ghost()
                                .icon(if dark { IconName::Sun } else { IconName::Moon })
                                .tooltip(if dark {
                                    t!("workspace.title_bar.to_light")
                                } else {
                                    t!("workspace.title_bar.to_dark")
                                })
                                .on_click(move |_, window, cx| {
                                    theme.dispatch_action(&ToggleTheme, window, cx)
                                }),
                        )
                    })
                    .child(
                        Button::new("open-settings")
                            .when(compact, |button| button.small())
                            .ghost()
                            .icon(CatalogIcon::Settings)
                            .accessibility_label(t!("workspace.title_bar.settings"))
                            .tooltip_with_action(
                                t!("workspace.title_bar.open_settings"),
                                &OpenSettings,
                                None,
                            )
                            .on_click(move |_, window, cx| {
                                settings.dispatch_action(&OpenSettings, window, cx)
                            }),
                    ),
            ),
    )
}

/// `child` laid out and drawn with [`CHROME_REM`] as its rem instead of
/// the window's (界面字号). It adds no box of its own: the child's layout
/// is its layout, as with `deferred`.
pub(super) struct FixedRem {
    child: AnyElement,
}

impl FixedRem {
    pub(super) fn new(child: impl IntoElement) -> Self {
        Self {
            child: child.into_any_element(),
        }
    }
}

impl Element for FixedRem {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = &mut self.child;
        let layout_id =
            window.with_rem_size(Some(CHROME_REM), |window| child.request_layout(window, cx));
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        window.with_rem_size(Some(CHROME_REM), |window| {
            child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        window.with_rem_size(Some(CHROME_REM), |window| child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Pixels, px};

    use super::{COMPACT_TITLE_BAR_HEIGHT, traffic_light_position};

    /// macOS's window buttons are 16 pixels high: as far from the bottom of
    /// the title bar as from its top, at either height.
    #[test]
    fn the_window_buttons_sit_in_the_middle_of_the_title_bar() {
        let button: Pixels = px(16.);
        let bar = gpui_kit::component::TITLE_BAR_HEIGHT;
        for (compact, bar) in [(false, bar), (true, COMPACT_TITLE_BAR_HEIGHT)] {
            let top = traffic_light_position(compact).y;
            assert_eq!(top + button + top, bar, "compact: {compact}");
        }
    }
}
