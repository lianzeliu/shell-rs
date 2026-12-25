//! The pieces every form dialog is put together from.

use std::rc::Rc;

use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    dialog::{AlertDialog, Dialog, DialogAction, DialogButtonProps, DialogClose, DialogFooter},
    notification::{Notification, NotificationType},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;

/// Open a dialog in the middle of its window, horizontally and vertically,
/// instead of the component default a tenth of the viewport down from the
/// top. Every dialog in the app opens through here (or the alert twin), so
/// they all sit in the same place: the main window's dialogs in the main
/// window, the settings and editor windows' dialogs in their own window.
/// The component caps the surface at the viewport minus a margin on each
/// side, so a small window shrinks the dialog instead of clipping it.
pub fn open_centered_dialog<F>(window: &mut Window, cx: &mut App, build: F)
where
    F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
{
    window.open_dialog(cx, move |dialog, window, cx| {
        build(dialog.centered(), window, cx)
    });
}

/// The alert-dialog twin of [`open_centered_dialog`]: confirmations sit in
/// the middle of their window too.
pub fn open_centered_alert_dialog<F>(window: &mut Window, cx: &mut App, build: F)
where
    F: Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
{
    window.open_alert_dialog(cx, move |alert, window, cx| {
        build(alert.centered(), window, cx)
    });
}

/// A form dialog's footer: 取消, and the button that commits the form.
pub fn commit_footer(id: &'static str, label: impl Into<SharedString>) -> DialogFooter {
    DialogFooter::new()
        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel"))))
        .child(DialogAction::new().child(Button::new(id).primary().label(label)))
}

/// Marks the notification a form's error is shown in, so a newer error
/// replaces the last one rather than stacking under it.
struct FormErrorNotification;

/// Why a form was not accepted, as an error notification over the dialog:
/// every add and edit dialog says it this way, not in a line under the form.
/// Its text has the `form-error` id, with the message as its label. A click
/// puts it away, and so does the dialog when it closes (each dialog calls
/// `dismiss_form_error` from its `on_close`).
pub fn form_error_notification(error: impl Into<SharedString>) -> Notification {
    let error = error.into();
    Notification::new()
        .with_type(NotificationType::Error)
        .id::<FormErrorNotification>()
        // Clicking a notification dismisses it once it has a click handler.
        .on_click(|_, _, _| {})
        .content(move |_, _, _| {
            div()
                .id("form-error")
                .test_support()
                .aria_label(error.clone())
                .text_sm()
                .child(error.clone())
                .into_any_element()
        })
}

/// Take a form's error notification away once its dialog has closed: the
/// error is about a form that is gone.
pub fn dismiss_form_error(window: &mut Window, cx: &mut App) {
    window.remove_notification::<FormErrorNotification>(cx);
}

/// A port field's value, when it is one: a number from 1 to 65535.
pub fn parse_port(port: &str) -> Option<u16> {
    port.trim().parse::<u16>().ok().filter(|port| *port != 0)
}

/// What runs when the user confirms a deletion.
pub type DeleteHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The confirmation every deletion of a saved thing shares: 删除“名称”？ with
/// a danger button. `description` says what goes with it, when anything does.
pub fn confirm_delete(
    name: &str,
    description: Option<SharedString>,
    on_delete: DeleteHandler,
    window: &mut Window,
    cx: &mut App,
) {
    confirm_danger(
        t!("common.delete_title", name = name),
        description,
        t!("common.delete"),
        on_delete,
        window,
        cx,
    );
}

/// A confirmation of something that cannot be taken back: `title` asks,
/// `description` says what follows, and the danger button names the verb.
pub fn confirm_danger(
    title: SharedString,
    description: Option<SharedString>,
    verb: impl Into<SharedString>,
    on_ok: DeleteHandler,
    window: &mut Window,
    cx: &mut App,
) {
    confirm_danger_with_cancel(
        title,
        description,
        verb,
        on_ok,
        Rc::new(|_, _| {}),
        window,
        cx,
    );
}

/// The same confirmation with an owner callback to discard a prepared command.
pub fn confirm_danger_with_cancel(
    title: SharedString,
    description: Option<SharedString>,
    verb: impl Into<SharedString>,
    on_ok: DeleteHandler,
    on_cancel: DeleteHandler,
    window: &mut Window,
    cx: &mut App,
) {
    let verb = verb.into();
    open_centered_alert_dialog(window, cx, move |alert, _, _| {
        alert
            .title(title.clone())
            .when_some(description.clone(), |alert, description| {
                alert.description(description)
            })
            .button_props(
                DialogButtonProps::default()
                    .ok_text(verb.clone())
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t!("common.cancel")),
            )
            .show_cancel(true)
            .on_ok({
                let on_ok = on_ok.clone();
                move |_, window, cx| {
                    on_ok(window, cx);
                    true
                }
            })
            .on_cancel({
                let on_cancel = on_cancel.clone();
                move |_, window, cx| {
                    on_cancel(window, cx);
                    true
                }
            })
    });
}

#[cfg(test)]
mod tests {
    use super::parse_port;

    #[test]
    fn a_port_field_is_a_number_from_1_to_65535() {
        assert_eq!(parse_port("22"), Some(22));
        assert_eq!(parse_port(" 8080 "), Some(8080));
        assert_eq!(parse_port("65535"), Some(65535));
        for port in ["0", "65536", "ssh", ""] {
            assert_eq!(parse_port(port), None, "{port:?}");
        }
    }
}
