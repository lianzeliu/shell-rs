//! The workspace's share of the links ShellRS is opened with (外部连接):
//! a bastion host runs `ShellRS ssh://user@host:port`, or with an Xshell
//! session file, the way it runs Xshell, or `ShellRS sftp://…`, the way it
//! runs WinSCP, and ShellRS connects without saving the host. The host
//! goes with its last tab.
//! And the folders it is opened with on macOS, from Finder.

use std::time::Duration;

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;

use crate::connection::RememberedSecrets;
use crate::host::{HostId, LinkKind, SshLink};
use crate::i18n::t;
use crate::instance::OpenLink;

use super::workspace_view::Workspace;

impl Workspace {
    /// 设置 › 关于 › 官网.
    pub(super) fn on_open_website(
        &mut self,
        _: &crate::app::OpenWebsite,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url(crate::app::WEBSITE);
    }

    /// Bring the window forward whenever ShellRS is opened while it is
    /// already running, and open the links it was opened with. The second
    /// copy only passes the word on and exits: two of them on one data
    /// directory would each keep their own copy of the hosts and write
    /// over the other's changes. 显示或隐藏 ShellRS, the key the system
    /// hears for it, and folders the system asks to open wait alike.
    ///
    /// Asked on a timer, like every other worker: the thread that hears
    /// the request never wakes the window itself.
    pub(super) fn serve_instance(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let served = this.update_in(cx, |this, window, cx| {
                    if crate::app::take_system_hotkey_press() {
                        this.on_show_or_hide_app(&crate::app::ShowOrHideApp, window, cx);
                    }
                    this.open_requested_folders(window, cx);
                    let Some(server) = this.instance_server.as_ref() else {
                        return;
                    };
                    if let Some(links) = server.take_activation() {
                        crate::app::bring_forward(window, cx);
                        if crate::app_lock::is_locked(cx) {
                            this.locked_links.extend(links);
                        } else {
                            for link in links {
                                this.open_link(link, window, cx);
                            }
                        }
                    }
                });
                if served.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Connect to what `link` names in a tab of its own across the window,
    /// a terminal or an SFTP tab by the link's scheme, a terminal for a
    /// session file, or say what is wrong with it.
    pub fn open_link(&mut self, link: OpenLink, window: &mut Window, cx: &mut Context<Self>) {
        if crate::app_lock::is_locked(cx) {
            self.locked_links.push(link);
            return;
        }
        let tab = link.tab.as_deref();
        let read = match &link.session {
            Some(session) => SshLink::from_session_file(session, tab),
            None => SshLink::parse(&link.url, tab),
        };
        match read {
            Ok(link) => {
                let kind = link.kind;
                let host = self
                    .store
                    .update(cx, |store, cx| store.insert_external(link, cx));
                match kind {
                    LinkKind::Ssh => self.connect_host(host, window, cx),
                    LinkKind::Sftp => {
                        self.open_explorer(host, RememberedSecrets::default(), window, cx)
                    }
                }
                // The sidebars are fixed in the layout: the tab opens
                // between the files and the host list, neither makes way.
            }
            Err(problem) => {
                let title = if link.session.is_some() {
                    t!("workspace.link.open_session_failed")
                } else {
                    t!("workspace.link.open_failed")
                };
                window.push_notification(Notification::error(problem).title(title), cx);
            }
        }
    }

    /// A local terminal in each folder the system has asked ShellRS to open
    /// since (issue #146), in front. While the app is locked they wait.
    pub fn open_requested_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::app_lock::is_locked(cx) {
            return;
        }
        let folders = crate::app::take_opened_folders();
        if folders.is_empty() {
            return;
        }
        crate::app::bring_forward(window, cx);
        for folder in folders {
            self.open_local_terminal_in(folder, window, cx);
        }
    }

    /// Forget a temporary host once its last tab has closed, with whatever
    /// it was still asking.
    pub(super) fn forget_unused_temporary_host(
        &mut self,
        host: HostId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.store.read(cx).is_temporary(host) || self.has_tabs(host, cx) {
            return;
        }
        self.cancel_prompts_for_host(host, window, cx);
        self.store
            .update(cx, |store, cx| store.remove_temporary(host, cx));
    }
}

/// Open the link ShellRS was started with, once the window is there: an
/// error notification needs the window's `Root`, which is only in place
/// after the closure building the window returns (see
/// [`super::notify_once_open`]).
pub fn open_link_once_open(
    workspace: &Entity<Workspace>,
    link: OpenLink,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = workspace.downgrade();
    window.defer(cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| workspace.open_link(link, window, cx))
            .ok();
    });
}
