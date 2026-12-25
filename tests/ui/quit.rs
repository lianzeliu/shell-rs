//! Quitting asks first while any tab is open, the start page being all
//! there is otherwise (退出前确认, issue #152), unless that is turned off.

use crate::support::*;
use shellrs::app::Quit;

/// Quit as ⌘Q does: from the app, wherever focus is.
fn quit(cx: &mut TestAppContext) {
    cx.update(|cx| cx.dispatch_action(&Quit));
    cx.run_until_parked();
}

/// The confirmation's button, while it is up.
fn confirmation(cx: &mut TestAppContext, handle: WindowHandle<Root>) -> Option<String> {
    in_frame(cx, handle, |window, _| {
        window
            .try_find("ok")
            .and_then(|ok| ok.label().map(str::to_string))
    })
}

fn set_confirm_quit(workspace: &Entity<Workspace>, on: bool, cx: &mut TestAppContext) {
    cx.update(|cx| {
        workspace
            .read(cx)
            .settings()
            .clone()
            .update(cx, |store, cx| {
                store.update(|settings| settings.window.confirm_quit = on, cx);
            });
    });
}

/// With no host connected at start: the start page is all there is.
fn open_start_page(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Workspace>) {
    open_workspace_with_store(cx, HostStore::empty())
}

fn open_a_tab(cx: &mut TestAppContext, handle: WindowHandle<Root>) {
    in_frame(cx, handle, |window, cx| {
        window.dispatch_action(Box::new(OpenSettings), cx)
    });
}

#[gpui_kit::test]
async fn the_start_page_alone_quits_without_asking(cx: &mut TestAppContext) {
    let (handle, _) = open_start_page(cx);
    quit(cx);
    assert_eq!(confirmation(cx, handle), None);
}

#[gpui_kit::test]
async fn a_connected_remote_terminal_asks_before_quitting(cx: &mut TestAppContext) {
    let (store, host) = one_host_store(AuthKind::NoPassword);
    let (handle, workspace) = open_workspace_with_store(cx, store);
    quit(cx);
    assert_eq!(confirmation(cx, handle), None, "nothing open yet");
    in_frame(cx, handle, |window, cx| {
        window.dispatch_action(Box::new(ConnectHost(host)), cx)
    });
    cx.wait_for(handle.into(), Duration::from_secs(2), |_, cx| {
        workspace.read(cx).has_connection(host, cx)
    })
    .await;
    quit(cx);
    assert_eq!(confirmation(cx, handle).as_deref(), Some("退出"));
}

/// Any tab counts, not only one with something running: the rule is the
/// tabs, so that it reads plainly.
#[gpui_kit::test]
async fn any_tab_asks_before_quitting(cx: &mut TestAppContext) {
    let (handle, _) = open_start_page(cx);
    in_frame(cx, handle, |window, cx| {
        window.dispatch_action(Box::new(OpenSettings), cx)
    });
    quit(cx);
    assert_eq!(confirmation(cx, handle).as_deref(), Some("退出"));
}

#[gpui_kit::test]
async fn quitting_asks_nothing_once_turned_off(cx: &mut TestAppContext) {
    let (handle, workspace) = open_start_page(cx);
    set_confirm_quit(&workspace, false, cx);
    open_a_tab(cx, handle);
    quit(cx);
    assert_eq!(confirmation(cx, handle), None);
}

/// Closing the window where that quits (Linux, as with the close button
/// gpui-kit draws under GNOME, and Windows without the tray): its place
/// is kept first, then it asks as quitting does (issue #172). The button
/// used to take the window down without either.
#[gpui_kit::test]
async fn closing_the_window_keeps_its_place_and_asks_as_quitting_does(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static KEPT: AtomicUsize = AtomicUsize::new(0);
    fn keep(_: &gpui_kit::Window, _: &App) {
        KEPT.fetch_add(1, Ordering::SeqCst);
    }
    let (handle, _) = open_start_page(cx);
    in_frame(cx, handle, |window, cx| {
        shellrs::app::hide_when_closed(window, cx, keep)
    });
    let close = |cx: &mut TestAppContext| {
        let closes = in_frame(cx, handle, |window, cx| {
            shellrs::app::quit_on_close(window, cx)
        });
        cx.run_until_parked();
        closes
    };

    // The start page alone: it closes, its place kept.
    assert!(close(cx));
    assert_eq!(KEPT.load(Ordering::SeqCst), 1);
    assert_eq!(confirmation(cx, handle), None);

    // A tab open: kept again, and asked about; the window stays.
    open_a_tab(cx, handle);
    assert!(!close(cx));
    assert_eq!(KEPT.load(Ordering::SeqCst), 2);
    assert_eq!(confirmation(cx, handle).as_deref(), Some("退出"));
}

/// The quit dialog's own buttons: 取消 and 退出 as before, and on Windows
/// 最小化到托盘 beside them. Choosing the tray closes only the dialog:
/// the window and its tabs stay, and quitting again asks again (the
/// choice is not remembered as a quit). Headless tests have no tray
/// service, so the native hide itself is for the real machine to verify.
#[gpui_kit::test]
async fn the_quit_dialog_offers_minimizing_to_the_tray(cx: &mut TestAppContext) {
    let (handle, _) = open_start_page(cx);
    open_a_tab(cx, handle);
    quit(cx);
    assert_eq!(confirmation(cx, handle).as_deref(), Some("退出"));
    let (cancel, tray) = in_frame(cx, handle, |window, _| {
        (
            window
                .try_find("cancel")
                .and_then(|b| b.label().map(str::to_string)),
            window
                .try_find("minimize-to-tray")
                .and_then(|b| b.label().map(str::to_string)),
        )
    });
    assert_eq!(cancel.as_deref(), Some("取消"));
    #[cfg(windows)]
    assert_eq!(tray.as_deref(), Some("最小化到托盘"));
    #[cfg(not(windows))]
    assert_eq!(tray, None);

    #[cfg(windows)]
    {
        in_frame(cx, handle, |window, cx| {
            window.click("minimize-to-tray", cx)
        });
        cx.run_until_parked();
        assert_eq!(confirmation(cx, handle), None, "dialog closed");
        quit(cx);
        assert_eq!(
            confirmation(cx, handle).as_deref(),
            Some("退出"),
            "still running, and asks again"
        );
    }
}

/// Dialogs sit in the middle of their window, not a tenth of the way down
/// from the top: both the plain and the alert surface are centered on the
/// viewport both ways. (The quit confirmation opens through the same
/// helpers; it is exercised above.)
#[gpui_kit::test]
async fn dialogs_are_centered_in_the_window(cx: &mut TestAppContext) {
    let (handle, _) = open_start_page(cx);
    for alert in [false, true] {
        in_frame(cx, handle, |window, cx| {
            if alert {
                shellrs::shared::open_centered_alert_dialog(window, cx, |alert, _, _| {
                    alert.title("居中")
                });
            } else {
                shellrs::shared::open_centered_dialog(window, cx, |dialog, _, _| {
                    dialog.title("居中")
                });
            }
        });
        cx.run_until_parked();
        let (surface, viewport) = in_frame(cx, handle, |window, _| {
            (window.find("surface").bounds(), window.viewport_size())
        });
        assert!(
            (surface.center().x - viewport.width / 2.).abs() < px(2.),
            "alert={alert} surface {surface:?} not horizontally centered in {viewport:?}"
        );
        assert!(
            (surface.center().y - viewport.height / 2.).abs() < px(2.),
            "alert={alert} surface {surface:?} not vertically centered in {viewport:?}"
        );
        in_frame(cx, handle, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.close_dialog(cx);
        });
        cx.run_until_parked();
    }
}
