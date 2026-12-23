//! 本机记录: the commands run in ShellRS's own terminals, kept on this
//! computer, the newest twenty of each host. A host whose shell keeps no
//! history of its own, or keeps it only as it exits (a router's ash, cut
//! off with the connection), still has its last commands here after a
//! restart.
//!
//! Kept in `command-history.json` beside the settings, as 撰写窗格's
//! history is in its own file. The commands are the user's own, typed at
//! a prompt that echoes: what a password prompt took is never recorded
//! (see the terminal's typed-line tracking).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many commands are kept of a host, the newest.
pub const LIMIT: usize = 20;

/// One command run here, and when, in seconds since 1970.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalEntry {
    pub command: String,
    pub at: i64,
}

/// Every host's commands, by the key the workspace gives the host (its
/// public id or a temporary connection's endpoint), newest first in each.
#[derive(Default)]
pub struct LocalHistory {
    hosts: HashMap<String, Vec<LocalEntry>>,
    /// Where it is kept; none keeps it until quitting.
    path: Option<PathBuf>,
}

/// The file.
#[derive(Serialize, Deserialize)]
struct Saved {
    hosts: HashMap<String, Vec<LocalEntry>>,
}

impl LocalHistory {
    /// The history kept at `path`, which keeps it from now on. Empty when
    /// there is none or it does not read: a convenience, as the window's
    /// place is.
    pub fn load(path: PathBuf) -> Self {
        let mut hosts = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
            .map(|saved| saved.hosts)
            .unwrap_or_default();
        // Records of the removed local terminals, under `local`, go with
        // them; a remote host's own records stay.
        hosts.remove("local");
        for entries in hosts.values_mut() {
            entries.retain(|entry| !entry.command.trim().is_empty());
            entries.truncate(LIMIT);
        }
        hosts.retain(|_, entries| !entries.is_empty());
        Self {
            hosts,
            path: Some(path),
        }
    }

    /// `host`'s commands, the newest first.
    pub fn entries(&self, host: &str) -> &[LocalEntry] {
        self.hosts.get(host).map_or(&[], Vec::as_slice)
    }

    /// `command` ran on `host` at `at`: kept at the front, a command
    /// already kept moving there instead of doubling, and the oldest past
    /// [`LIMIT`] going.
    pub fn record(&mut self, host: &str, command: &str, at: i64) {
        let command = command.trim();
        if command.is_empty() {
            return;
        }
        let entries = self.hosts.entry(host.to_owned()).or_default();
        entries.retain(|entry| entry.command != command);
        entries.insert(
            0,
            LocalEntry {
                command: command.to_owned(),
                at,
            },
        );
        entries.truncate(LIMIT);
        self.save();
    }

    /// Take `command` out of `host`'s commands.
    pub fn remove(&mut self, host: &str, command: &str) {
        let Some(entries) = self.hosts.get_mut(host) else {
            return;
        };
        let before = entries.len();
        entries.retain(|entry| entry.command != command);
        if entries.len() == before {
            return;
        }
        if entries.is_empty() {
            self.hosts.remove(host);
        }
        self.save();
    }

    /// Take all of `host`'s commands out.
    pub fn clear(&mut self, host: &str) {
        if self.hosts.remove(host).is_some() {
            self.save();
        }
    }

    fn save(&self) {
        if let Some(path) = &self.path {
            write(&self.hosts, path);
        }
    }
}

/// Written whole, through a temporary file, as the settings are. A failure
/// is only logged: the history stays until quitting.
fn write(hosts: &HashMap<String, Vec<LocalEntry>>, path: &Path) {
    let written = (|| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let saved = Saved {
            hosts: hosts.clone(),
        };
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&saved)?)?;
        std::fs::rename(temporary, path)
    })();
    if let Err(error) = written {
        eprintln!("shellrs: cannot save the local command history: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, LocalHistory};

    fn commands<'a>(history: &'a LocalHistory, host: &str) -> Vec<&'a str> {
        history
            .entries(host)
            .iter()
            .map(|entry| entry.command.as_str())
            .collect()
    }

    #[test]
    fn only_the_newest_twenty_are_kept() {
        let mut history = LocalHistory::default();
        for n in 0..LIMIT + 3 {
            history.record("router", &format!("echo {n}"), n as i64);
        }
        let kept = commands(&history, "router");
        assert_eq!(kept.len(), LIMIT);
        assert_eq!(kept.first(), Some(&"echo 22"));
        assert_eq!(kept.last(), Some(&"echo 3"));
    }

    #[test]
    fn a_command_run_again_moves_to_the_front_once() {
        let mut history = LocalHistory::default();
        history.record("router", "ls", 1);
        history.record("router", "uptime", 2);
        history.record("router", "ls", 3);
        assert_eq!(commands(&history, "router"), ["ls", "uptime"]);
        assert_eq!(history.entries("router")[0].at, 3);
    }

    #[test]
    fn hosts_keep_their_own_and_empty_commands_are_not_kept() {
        let mut history = LocalHistory::default();
        history.record("router", "ls", 1);
        history.record("switch", "pwd", 2);
        history.record("router", "  ", 3);
        assert_eq!(commands(&history, "router"), ["ls"]);
        assert_eq!(commands(&history, "switch"), ["pwd"]);
        assert!(commands(&history, "elsewhere").is_empty());
    }

    #[test]
    fn one_command_or_all_of_a_host_can_be_taken_out() {
        let mut history = LocalHistory::default();
        history.record("router", "ls", 1);
        history.record("router", "uptime", 2);
        history.record("switch", "pwd", 3);
        history.remove("router", "ls");
        assert_eq!(commands(&history, "router"), ["uptime"]);
        history.clear("router");
        assert!(commands(&history, "router").is_empty());
        assert_eq!(commands(&history, "switch"), ["pwd"]);
    }

    #[test]
    fn records_of_the_removed_local_terminals_are_dropped_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("command-history.json");
        std::fs::write(
            &path,
            r#"{"hosts":{"local":[{"command":"ls","at":1}],"router":[{"command":"uptime","at":2}]}}"#,
        )
        .unwrap();
        let history = LocalHistory::load(path);
        assert!(commands(&history, "local").is_empty());
        assert_eq!(commands(&history, "router"), ["uptime"]);
    }

    #[test]
    fn the_history_is_there_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("command-history.json");
        let mut history = LocalHistory::load(path.clone());
        history.record("router", "ls", 1);
        history.record("switch", "pwd", 2);
        drop(history);
        let history = LocalHistory::load(path.clone());
        assert_eq!(commands(&history, "router"), ["ls"]);
        assert_eq!(commands(&history, "switch"), ["pwd"]);
        // Unreadable, it starts empty, and is written anew.
        std::fs::write(&path, "not json").unwrap();
        let mut history = LocalHistory::load(path.clone());
        assert!(commands(&history, "router").is_empty());
        history.record("router", "uptime", 3);
        let history = LocalHistory::load(path);
        assert_eq!(commands(&history, "router"), ["uptime"]);
    }
}
