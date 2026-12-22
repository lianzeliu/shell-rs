//! The fixed WindTerm-style layout's pure state decisions: which page the
//! right sidebar shows, which terminal the left file sidebar follows, and
//! why it is empty when it is. Kept free of entities so the choices are
//! unit-testable without a window; `tools.rs` gathers the inputs from the
//! workspace and applies the result.

use std::time::Duration;

use crate::host::ConnectionState;
use crate::terminal::{LocalTerminalId, RemoteTerminalId};

/// A page of the right sidebar. 主机 and 工具 are its two tabs; 端口转发
/// and 凭据 have no tab of their own and are reached from the title bar,
/// which used to switch the left sidebar's list to them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RightPage {
    #[default]
    Hosts,
    Tools,
    Forwards,
    Credentials,
}

impl RightPage {
    /// The tab that stays marked while this page shows: the two lists the
    /// title bar reaches mark neither tab.
    pub(super) fn tab(self) -> Option<Self> {
        match self {
            Self::Hosts | Self::Tools => Some(self),
            Self::Forwards | Self::Credentials => None,
        }
    }

    /// Picking a tool in the switch always lands on the tools page, even
    /// from a title-bar list.
    pub(super) fn after_tool_pick() -> Self {
        Self::Tools
    }

    /// The tool sidebar's own toggle (its shortcut): between the two tabs,
    /// never hiding the sidebar.
    pub(super) fn toggled(self) -> Self {
        match self {
            Self::Tools => Self::Hosts,
            _ => Self::Tools,
        }
    }
}

/// The terminal the left file sidebar follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileTarget {
    Remote(RemoteTerminalId),
    Local(LocalTerminalId),
}

/// Why the left file sidebar has no files to show. Each reads as its own
/// sentence in the sidebar; none of them is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileEmpty {
    /// No terminal is open, or none has been in front yet.
    NoSession,
    /// The terminal in front is still connecting.
    Connecting,
    /// The terminal in front is not connected.
    NotConnected,
    /// A Telnet, serial or bastion-host terminal: no SFTP beside it.
    NonSsh,
    /// An SFTP tab is in front and its host has no terminal: the files are
    /// the tab itself, in the center.
    SftpTab,
    /// A local terminal whose files could not be made.
    LocalUnavailable,
}

impl FileEmpty {
    /// Why a remote terminal has no files yet, or `None` once it is an SSH
    /// terminal and connected.
    pub(super) fn for_remote(is_ssh: bool, state: ConnectionState) -> Option<Self> {
        if !is_ssh {
            return Some(Self::NonSsh);
        }
        match state {
            ConnectionState::Connected => None,
            ConnectionState::Connecting => Some(Self::Connecting),
            ConnectionState::Disconnected => Some(Self::NotConnected),
        }
    }
}

/// What is in front, as far as the file sidebar cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrontTab {
    Remote(RemoteTerminalId),
    Local(LocalTerminalId),
    /// An SFTP tab or a remote file's editor, and a terminal of the same
    /// host when one is open: the files follow that terminal, never
    /// another host's.
    HostFiles(Option<RemoteTerminalId>),
    /// The settings, 状态, the start page, or nothing.
    Other,
}

/// Which terminal's files the left sidebar shows.
///
/// The tab in front decides; behind the settings or the start page the
/// files stay with the terminal last in front (`last`, already checked to
/// still exist), so opening those does not empty the sidebar, and with no
/// such terminal, with one that shows in a split (`visible`).
pub(super) fn choose_file_target(
    front: FrontTab,
    last: Option<FileTarget>,
    visible: Option<FileTarget>,
) -> Result<FileTarget, FileEmpty> {
    match front {
        FrontTab::Remote(id) => Ok(FileTarget::Remote(id)),
        FrontTab::Local(id) => Ok(FileTarget::Local(id)),
        FrontTab::HostFiles(Some(id)) => Ok(FileTarget::Remote(id)),
        FrontTab::HostFiles(None) => Err(FileEmpty::SftpTab),
        FrontTab::Other => last.or(visible).ok_or(FileEmpty::NoSession),
    }
}

/// The terminal a click on a host switches to: the one in front when it is
/// that host's, else the newest of the host's terminals; `None` when the
/// host has none and the click connects instead.
pub(super) fn activation_terminal(
    existing: &[RemoteTerminalId],
    front: Option<RemoteTerminalId>,
) -> Option<RemoteTerminalId> {
    front
        .filter(|id| existing.contains(id))
        .or_else(|| existing.iter().max_by_key(|id| id.0).copied())
}

/// How long a connection has been up, as hours, minutes and seconds for
/// the current-host block to put in words.
pub(super) fn connected_for(elapsed: Duration) -> (u64, u64, u64) {
    let seconds = elapsed.as_secs();
    (seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(id: u64) -> FileTarget {
        FileTarget::Remote(RemoteTerminalId(id))
    }

    #[test]
    fn the_files_follow_the_terminal_in_front() {
        assert_eq!(
            choose_file_target(FrontTab::Remote(RemoteTerminalId(2)), Some(remote(1)), None),
            Ok(remote(2))
        );
        assert_eq!(
            choose_file_target(
                FrontTab::Local(LocalTerminalId(3)),
                Some(remote(1)),
                Some(remote(2))
            ),
            Ok(FileTarget::Local(LocalTerminalId(3)))
        );
    }

    #[test]
    fn an_sftp_tab_follows_its_own_hosts_terminal_or_says_so() {
        assert_eq!(
            choose_file_target(
                FrontTab::HostFiles(Some(RemoteTerminalId(4))),
                Some(remote(1)),
                None
            ),
            Ok(remote(4)),
            "never the last terminal of another host"
        );
        assert_eq!(
            choose_file_target(FrontTab::HostFiles(None), Some(remote(1)), Some(remote(2))),
            Err(FileEmpty::SftpTab)
        );
    }

    #[test]
    fn behind_other_tabs_the_files_stay_with_the_last_terminal() {
        assert_eq!(
            choose_file_target(FrontTab::Other, Some(remote(1)), Some(remote(2))),
            Ok(remote(1))
        );
        assert_eq!(
            choose_file_target(FrontTab::Other, None, Some(remote(2))),
            Ok(remote(2))
        );
        assert_eq!(
            choose_file_target(FrontTab::Other, None, None),
            Err(FileEmpty::NoSession)
        );
    }

    #[test]
    fn a_remote_terminal_says_why_it_has_no_files() {
        assert_eq!(
            FileEmpty::for_remote(false, ConnectionState::Connected),
            Some(FileEmpty::NonSsh)
        );
        assert_eq!(
            FileEmpty::for_remote(true, ConnectionState::Connecting),
            Some(FileEmpty::Connecting)
        );
        assert_eq!(
            FileEmpty::for_remote(true, ConnectionState::Disconnected),
            Some(FileEmpty::NotConnected)
        );
        assert_eq!(
            FileEmpty::for_remote(true, ConnectionState::Connected),
            None
        );
    }

    #[test]
    fn a_host_click_switches_to_its_terminal_or_connects() {
        let existing = [RemoteTerminalId(1), RemoteTerminalId(5)];
        assert_eq!(
            activation_terminal(&existing, Some(RemoteTerminalId(1))),
            Some(RemoteTerminalId(1)),
            "the one in front stays"
        );
        assert_eq!(
            activation_terminal(&existing, Some(RemoteTerminalId(9))),
            Some(RemoteTerminalId(5)),
            "else the newest of the host's"
        );
        assert_eq!(activation_terminal(&[], None), None);
    }

    #[test]
    fn the_right_pages_toggle_between_the_two_tabs() {
        assert_eq!(RightPage::default(), RightPage::Hosts);
        assert_eq!(RightPage::Hosts.toggled(), RightPage::Tools);
        assert_eq!(RightPage::Tools.toggled(), RightPage::Hosts);
        assert_eq!(RightPage::Forwards.toggled(), RightPage::Tools);
        assert_eq!(RightPage::after_tool_pick(), RightPage::Tools);
        assert_eq!(RightPage::Hosts.tab(), Some(RightPage::Hosts));
        assert_eq!(RightPage::Tools.tab(), Some(RightPage::Tools));
        assert_eq!(RightPage::Forwards.tab(), None);
        assert_eq!(RightPage::Credentials.tab(), None);
    }

    #[test]
    fn connected_time_splits_into_hours_minutes_seconds() {
        assert_eq!(connected_for(Duration::from_secs(0)), (0, 0, 0));
        assert_eq!(connected_for(Duration::from_secs(61)), (0, 1, 1));
        assert_eq!(connected_for(Duration::from_secs(7_560)), (2, 6, 0));
    }
}
