//! The folders of this computer SFTP starts from: 默认打开目录, where the
//! local side of a new tab opens, and the folder downloads were last sent
//! to, which they still go to until the local side moves.

use crate::support::*;
use gpui_kit::Focusable as _;
use shellrs::app::{ExplorerAction, ExplorerCommand};
use shellrs::explorer::LocalFolders;

fn local_folders(cx: &mut TestAppContext, workspace: &Entity<Workspace>) -> LocalFolders {
    cx.update(|cx| {
        let settings = workspace.read(cx).settings().read(cx);
        settings.settings().local_folders
    })
}

fn set_local_folders(
    cx: &mut TestAppContext,
    workspace: &Entity<Workspace>,
    change: impl FnOnce(&mut LocalFolders),
) {
    let settings = cx.update(|cx| workspace.read(cx).settings().clone());
    cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.update(|settings| change(&mut settings.local_folders), cx)
        })
    });
    cx.run_until_parked();
}

/// Through the workspace's focus: after a dialog closes nothing holds it.
fn dispatch(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    workspace: &Entity<Workspace>,
    action: Box<dyn gpui_kit::Action>,
) {
    in_frame(cx, handle, |window, cx| {
        let focus = workspace.read(cx).focus_handle(cx);
        focus.dispatch_action(action.as_ref(), window, cx)
    });
}

fn send(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    workspace: &Entity<Workspace>,
    tab: u64,
    command: ExplorerCommand,
) {
    let action = ExplorerAction::new(ExplorerId(tab), command);
    dispatch(cx, handle, workspace, Box::new(action));
}

/// Open another SFTP tab and wait for both its sides.
async fn open_tab(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    workspace: &Entity<Workspace>,
    tab: u64,
) {
    let open = Box::new(OpenExplorer(HostId(DB_01)));
    dispatch(cx, handle, workspace, open);
    cx.wait_for(handle.into(), Duration::from_secs(2), move |window, cx| {
        window.render_frame(cx);
        ["local-pane", "remote-pane"].iter().all(|pane| {
            window.try_find((*pane, tab)).is_some()
                && window
                    .within((*pane, tab))
                    .try_find("file:文件 甲.txt")
                    .is_some()
        })
    })
    .await;
}

fn local_path(cx: &mut TestAppContext, workspace: &Entity<Workspace>, tab: u64) -> String {
    cx.update(|cx| {
        let explorer = workspace.read(cx).explorer(ExplorerId(tab)).unwrap();
        explorer.read(cx).local().read(cx).path()
    })
}

/// F5 on a remote file: it downloads straight away, no question, and
/// this is the folder it went to.
async fn downloaded_to(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    tab: u64,
    provider: &Arc<FakeSftpProvider>,
) -> String {
    let before = provider.downloads.lock().unwrap().len();
    in_frame(cx, handle, |window, cx| {
        window
            .within(("remote-pane", tab))
            .click("name:文件 甲.txt", cx);
        window.press("f5", cx);
    });
    // A remembered folder is checked in the background first.
    let waiting = provider.clone();
    cx.wait_for(handle.into(), Duration::from_secs(2), move |window, cx| {
        window.render_frame(cx);
        waiting.downloads.lock().unwrap().len() > before
    })
    .await;
    in_frame(cx, handle, |window, _| {
        assert!(window.try_find("download-confirm").is_none());
    });
    let destination = provider
        .downloads
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .destination()
        .to_string_lossy()
        .into_owned();
    // Finish it and clear it, so the next download is not queued behind it.
    {
        use shellrs::sftp::{TransferPhase, TransferProgress};
        // Every connection the provider made: which of them is this
        // tab's is not worth tracking here.
        for send in provider.events.lock().unwrap().iter() {
            send.send_blocking(SftpEvent::Progress(TransferProgress::new(
                TransferPhase::Completed,
            )))
            .unwrap();
            send.send_blocking(SftpEvent::Idle).unwrap();
        }
    }
    cx.run_until_parked();
    in_frame(cx, handle, |window, cx| {
        if window.try_find("clear-finished-transfers").is_some() {
            window.click("clear-finished-transfers", cx);
        }
    });
    cx.run_until_parked();
    destination
}

#[gpui_kit::test]
async fn a_new_tab_opens_its_local_side_in_the_default_folder(cx: &mut TestAppContext) {
    let local = FakeLocalDirectory::default();
    let provider = Arc::new(FakeSftpProvider::default());
    let (handle, workspace) = open_workspace_with_services(cx, provider.clone(), local.clone());

    // Not set: home, as ever.
    open_tab(cx, handle, &workspace, SFTP_TAB).await;
    assert_eq!(local_path(cx, &workspace, SFTP_TAB), "/local/tester");

    // Set: there, without reading home first. The open tab stays.
    set_local_folders(cx, &workspace, |folders| {
        folders.start = Some("/work".into())
    });
    local.listed.lock().unwrap().clear();
    open_tab(cx, handle, &workspace, SFTP_TAB + 1).await;
    assert_eq!(local_path(cx, &workspace, SFTP_TAB + 1), "/work");
    assert_eq!(
        *local.listed.lock().unwrap(),
        [std::path::PathBuf::from("/work")]
    );
    assert_eq!(local_path(cx, &workspace, SFTP_TAB), "/local/tester");
    // Downloads go to the pane's folder, and 主目录 is still home.
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 1, &provider).await,
        "/work"
    );
    let home = ExplorerCommand::Home { remote: false };
    send(cx, handle, &workspace, SFTP_TAB + 1, home);
    assert_eq!(local_path(cx, &workspace, SFTP_TAB + 1), "/local/tester");

    // `~` is home.
    set_local_folders(cx, &workspace, |folders| {
        folders.start = Some("~/code".into())
    });
    open_tab(cx, handle, &workspace, SFTP_TAB + 2).await;
    assert_eq!(
        local_path(cx, &workspace, SFTP_TAB + 2),
        "/local/tester/code"
    );

    // Gone, such as on a drive that is unplugged: home, with no error.
    local.missing.lock().unwrap().insert("/usb".into());
    set_local_folders(cx, &workspace, |folders| {
        folders.start = Some("/usb".into())
    });
    open_tab(cx, handle, &workspace, SFTP_TAB + 3).await;
    assert_eq!(local_path(cx, &workspace, SFTP_TAB + 3), "/local/tester");
    cx.update(|cx| {
        let explorer = workspace.read(cx).explorer(ExplorerId(SFTP_TAB + 3));
        let local = explorer.unwrap().read(cx).local().read(cx);
        assert_eq!(local.problem(), None);
    });
}

#[gpui_kit::test]
async fn a_download_goes_to_the_folder_chosen_last(cx: &mut TestAppContext) {
    let local = FakeLocalDirectory::default();
    let provider = Arc::new(FakeSftpProvider::default());
    let (handle, workspace) = open_workspace_with_services(cx, provider.clone(), local.clone());
    open_tab(cx, handle, &workspace, SFTP_TAB).await;

    // None chosen: the local side's folder.
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB, &provider).await,
        "/local/tester"
    );

    // One chosen before downloads stopped asking is still where they go,
    // in this tab and in a new one whose local side is elsewhere.
    set_local_folders(cx, &workspace, |folders| {
        folders.download = Some("/picked".into())
    });
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB, &provider).await,
        "/picked"
    );
    open_tab(cx, handle, &workspace, SFTP_TAB + 1).await;
    assert_eq!(local_path(cx, &workspace, SFTP_TAB + 1), "/local/tester");
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 1, &provider).await,
        "/picked"
    );

    // Reading the local side again is no move; going somewhere is, and
    // downloads follow it, as in WinSCP.
    let refresh = ExplorerCommand::Refresh { remote: false };
    send(cx, handle, &workspace, SFTP_TAB + 1, refresh);
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 1, &provider).await,
        "/picked"
    );
    let go = ExplorerCommand::Navigate {
        remote: false,
        path: "/project".into(),
    };
    send(cx, handle, &workspace, SFTP_TAB + 1, go);
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 1, &provider).await,
        "/project"
    );

    // Gone since: the local side's folder.
    set_local_folders(cx, &workspace, |folders| {
        folders.download = Some("/typed".into())
    });
    open_tab(cx, handle, &workspace, SFTP_TAB + 2).await;
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 2, &provider).await,
        "/typed"
    );
    local.missing.lock().unwrap().insert("/typed".into());
    assert_eq!(
        downloaded_to(cx, handle, SFTP_TAB + 2, &provider).await,
        "/local/tester"
    );
}

#[gpui_kit::test]
async fn the_default_folder_is_set_in_the_sftp_settings(cx: &mut TestAppContext) {
    let provider = Arc::new(FakeSftpProvider::default());
    let (handle, workspace) = open_workspace_with_sftp(cx, provider);
    in_frame(cx, handle, |window, cx| window.click("open-settings", cx));
    let handle = settings_handle(cx, &workspace);
    in_frame(cx, handle, |window, cx| {
        window.within("settings").click("0-2", cx)
    });
    in_frame(cx, handle, |window, cx| {
        assert_eq!(window.find("local-folder").value(), Some(""));
        window.click("local-folder", cx);
        window.input("~/work ", cx);
    });
    // Blanks around it go.
    assert_eq!(
        local_folders(cx, &workspace).start.as_deref(),
        Some("~/work")
    );

    in_frame(cx, handle, |window, cx| {
        window.click("browse-local-folder", cx)
    });
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec!["/picked folder".into()])
    });
    cx.run_until_parked();
    in_frame(cx, handle, |window, _| {
        assert_eq!(window.find("local-folder").value(), Some("/picked folder"))
    });
    assert_eq!(
        cx.update(|cx| LocalFolders::current(cx).start).as_deref(),
        Some("/picked folder")
    );
    // Choosing it is not choosing where downloads go.
    assert_eq!(local_folders(cx, &workspace).download, None);
}
