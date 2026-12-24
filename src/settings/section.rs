//! One section of a settings page: a heading over its items, on the
//! page itself. The sidebar lists the categories only, one level: a
//! `SettingGroup` title would also become a sidebar submenu entry, so
//! sections carry their heading as their first item instead.

use gpui_kit::component::{
    ActiveTheme as _,
    label::Label,
    setting::{SettingGroup, SettingItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn section(title: impl Into<SharedString>) -> SettingGroup {
    SettingGroup::new().item(heading(title.into(), None))
}

pub(super) fn section_with_description(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
) -> SettingGroup {
    SettingGroup::new().item(heading(title.into(), Some(description.into())))
}

fn heading(title: SharedString, description: Option<SharedString>) -> SettingItem {
    let keywords = [title.clone()];
    SettingItem::render(move |_, _, cx| {
        v_flex()
            .gap_1()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .when_some(description.clone(), |this, description| {
                this.child(
                    Label::new(description)
                        .text_sm()
                        .text_color(cx.theme().muted_foreground),
                )
            })
    })
    .keywords(keywords)
}
