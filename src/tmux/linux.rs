//! Reading and running a host's tmux: the commands, what is typed into the
//! terminal, and the parser for what the reading prints.
//!
//! tmux keeps each user's sessions apart, so the sessions are those of the
//! user the terminal is now: after `sudo -i` or `su`, not the login's but
//! that user's (`TmuxTable::user`), which the commands are then run as.
//! They are what `tmux ls` typed there would list, and can be attached.

use std::collections::HashMap;

use super::model::{TmuxSession, TmuxTable, TmuxUser, valid_id, valid_name, valid_tty};
use crate::i18n::t;

/// Where `tmux` may be besides the login's `PATH`: built by hand, or by
/// Homebrew on a Mac.
const TMUX_PATH: &str = "export PATH=$PATH:/usr/local/bin:/opt/homebrew/bin; ";

/// `text` in double quotes for `sh`, which expands nothing in it.
fn double_quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        if matches!(character, '"' | '$' | '`' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

/// Finds the user the terminal is now and the tty that user's shell or tmux
/// is on, from the host's processes: 「0 pts/4」.
///
/// `p` is the connection's `sshd`: it started both the terminal's shell and
/// this command, and of its children only the shell has a terminal. From
/// that shell to the program in front on its tty, and on where that one
/// started another on a tty of its own (`sudo`, `su -P`). Then back up to
/// the nearest shell or tmux: `sudo vim` leaves the terminal its user.
///
/// Reads `ps` lines (pid, parent, uid, tty, state, name), or Linux's
/// `/proc/*/stat` and the `Uid:` lines of `/proc/*/status` where `ps`
/// (BusyBox's) takes no such columns.
const SEAT_AWK: &str = r#"
function above(q, n) { for (n = 0; n < 99 && (q in up); n++) { if (q == at) return n; q = up[q] } return -1 }
$2 ~ /^[(]/ { q = $1; s = $0; sub("^.*[)] ", "", s); split(s, a, " "); n = $0; sub("^[^(]*[(]", "", n); sub("[)][^)]*$", "", n);
up[q] = a[2]; name[q] = n; front[q] = a[6] > 0 && a[3] == a[6]; m = int(a[5] / 256) % 4096; k = a[5] % 256 + int(a[5] / 1048576) * 256;
if (m >= 136 && m <= 143) tty[q] = "pts/" ((m - 136) * 256 + k); else if (m == 4) tty[q] = "tty" k; next }
$1 ~ /status:Uid:$/ { q = $1; sub("/status:Uid:$", "", q); sub("^.*/", "", q); uid[q] = $3; next }
$1 ~ /^[0-9]+$/ { up[$1] = $2; uid[$1] = $3; if ($4 ~ /[0-9a-z]/) tty[$1] = $4; front[$1] = $5 ~ /[+]/; name[$1] = $6 }
END { at = 0; for (q in tty) if (up[q] == p && (at == 0 || q + 0 < at + 0)) at = q;
if (at == 0) exit; first = at;
for (i = 0; i < 20; i++) { on = at; far = 0;
for (q in tty) if (tty[q] == tty[at] && front[q]) { n = above(q); if (n > far) { far = n; on = q } }
next_at = 0; for (q in tty) if (up[q] == on) { if (tty[q] == tty[at]) continue; next_at = q }
if (next_at == 0) break; at = next_at }
at = first; for (i = 0; i < 99; i++) { if (on == first) break; n = name[on]; sub("^.*/", "", n); sub("^-", "", n);
if (n ~ /^tmux/ || n ~ /^(ba|z|fi|da|a|k|mk|c|tc|ya|o|el|x)?sh$/ || n == "nu" || n == "pwsh" || n == "busybox") break; on = up[on] }
print uid[on], tty[on] }"#;

/// Makes `tmux` in a script run as the user with `uid`, a number or a
/// variable of the script's: as itself for the login's own; root uses the
/// user's socket, which tmux lets it; anyone else needs a `sudo` that asks
/// for no password. `sudo` is given tmux by its path, having a `PATH` of its
/// own.
fn as_user(uid: &str) -> String {
    format!(
        "m=$(command -v tmux); tmux() {{ if test \"$(id -u)\" = \"{uid}\"; then \"$m\" \"$@\"; \
         elif test \"$(id -u)\" = 0; then \"$m\" -S \"/tmp/tmux-{uid}/default\" \"$@\"; \
         else sudo -n -u \"#{uid}\" \"$m\" \"$@\"; fi; }}; "
    )
}

/// What the tmux tool runs on the host for a reading: the terminal's user
/// when it is not the login, tmux's version, the terminal's tty, the clients
/// attached to sessions, then the sessions, each part under an `@@` line of
/// its own, and how listing the sessions exited. Only `@@missing` without
/// tmux, and `@@denied` after the user when the login cannot run tmux as it.
///
/// Up from this shell to the first `sshd` (or Dropbear), whose child with a
/// tty is the terminal's shell; [`SEAT_AWK`] goes on from there. The client
/// on the tty it finds, if any, is the terminal's, and its session the one
/// the terminal is in.
///
/// One line, in single quotes for `sh -c`, so that whatever the login shell
/// is (bash, zsh, fish, csh) it hands the script to `sh` untouched: the
/// script has no single quote and no `!` for csh to expand.
pub fn command() -> String {
    format!(
        "sh -c '{TMUX_PATH}if command -v tmux >/dev/null 2>&1; then \
         p=$$; while test \"$p\" -gt 1 2>/dev/null; do \
         c=$(ps -o comm= -p \"$p\" 2>/dev/null); \
         case ${{c:-$(cat /proc/$p/comm 2>/dev/null)}} in *sshd*|*dropbear*) break;; esac; \
         q=$(ps -o ppid= -p \"$p\" 2>/dev/null | tr -d \" \"); \
         p=${{q:-$(sed -n \"s/^PPid:[^0-9]*//p\" /proc/$p/status 2>/dev/null)}}; done; \
         s=; if test \"$p\" -gt 1 2>/dev/null; then a={seat}; \
         s=$(ps -A -o pid= -o ppid= -o uid= -o tty= -o stat= -o comm= 2>/dev/null | awk -v p=\"$p\" \"$a\" 2>/dev/null); \
         test -n \"$s\" || s=$( (cat /proc/[0-9]*/stat; grep -H \"^Uid:\" /proc/[0-9]*/status) 2>/dev/null | awk -v p=\"$p\" \"$a\" 2>/dev/null); fi; \
         u=${{s%% *}}; i=$(id -u); u=${{u:-$i}}; {as_user}\
         if test \"$u\" = \"$i\"; then v=$(tmux -V 2>&1); d=0; else \
         n=$( (getent passwd \"$u\" || grep \"^[^:]*:[^:]*:$u:\" /etc/passwd || id -un \"$u\") 2>/dev/null); \
         echo @@user; echo \"$u ${{n%%:*}}\"; v=$(tmux -V 2>/dev/null); d=$?; fi; \
         if test \"$d\" = 0; then \
         echo @@version; echo \"$v\"; echo @@tty; echo \"${{s#* }}\"; \
         echo @@clients; tmux -u list-clients -F \"#{{client_tty}} #{{session_id}}\" 2>/dev/null; \
         echo @@sessions; tmux -u list-sessions \
         -F \"#{{session_id}}:#{{session_attached}}:#{{session_windows}}:#{{session_name}}:#{{session_path}}\" 2>&1; \
         echo \"@@status $?\"; \
         else echo @@denied; fi; \
         else echo @@missing; fi'",
        seat = double_quoted(&SEAT_AWK.trim().replace('\n', " ")),
        as_user = as_user("$u"),
    )
}

/// `script`, run as `user` when not the login, saying how it went in an
/// `@@status` line with tmux's complaint before it.
fn with_status(script: &str, user: Option<u32>) -> String {
    let as_user = user.map_or(String::new(), |uid| as_user(&uid.to_string()));
    format!("sh -c '{TMUX_PATH}{as_user}{script} 2>&1; echo @@status $?'")
}

/// What moves the terminal's `client` over to the session `id`. This and
/// the commands below run as `user`, the reading's [`TmuxTable::uid`].
pub fn switch_command(client: &str, id: &str, user: Option<u32>) -> Option<String> {
    (valid_tty(client) && valid_id(id))
        .then(|| with_status(&format!("tmux switch-client -c {client} -t \\{id}"), user))
}

/// What starts a session called `name`, or numbered by tmux, and moves the
/// terminal's `client` over to it.
pub fn new_command(name: Option<&str>, client: &str, user: Option<u32>) -> Option<String> {
    let name = match name {
        Some(name) if !valid_name(name) => return None,
        Some(name) => format!(" -s {name}"),
        None => String::new(),
    };
    valid_tty(client).then(|| {
        with_status(
            &format!(
                "if id=$(tmux new-session -d{name} -P -F \"#{{session_id}}\" 2>&1); \
             then tmux switch-client -c {client} -t \"$id\"; else echo \"$id\"; false; fi"
            ),
            user,
        )
    })
}

/// What detaches the terminal's `client`, leaving its session running.
pub fn detach_command(client: &str, user: Option<u32>) -> Option<String> {
    valid_tty(client).then(|| with_status(&format!("tmux detach-client -t {client}"), user))
}

/// What gives the session `id` the name `name`.
pub fn rename_command(id: &str, name: &str, user: Option<u32>) -> Option<String> {
    (valid_id(id) && valid_name(name))
        .then(|| with_status(&format!("tmux rename-session -t \\{id} {name}"), user))
}

/// What ends the session `id` and every program in it.
pub fn kill_command(id: &str, user: Option<u32>) -> Option<String> {
    valid_id(id).then(|| with_status(&format!("tmux kill-session -t \\{id}"), user))
}

/// What is typed into a terminal not in tmux to attach it to `session`:
/// by name when the name can be typed as it is, else by id, in single
/// quotes, which every login shell keeps as they are.
pub fn attach_typed(session: &TmuxSession) -> String {
    if valid_name(&session.name) {
        format!("tmux attach -t {}", session.name)
    } else {
        format!("tmux attach -t '{}'", session.id)
    }
}

/// What is typed into a terminal not in tmux to start a session called
/// `name`, or numbered by tmux, there.
pub fn new_typed(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("tmux new -s {name}"),
        None => "tmux new".to_owned(),
    }
}

/// How a command went, from what `with_status` printed: why not, when it
/// did not.
pub fn done(output: &str) -> Result<(), String> {
    let (said, status) = output
        .rsplit_once("@@status")
        .ok_or_else(|| t!("tools.no_answer").to_string())?;
    match status.trim() {
        "0" => Ok(()),
        status => match said.lines().map(str::trim).find(|line| !line.is_empty()) {
            Some(line) => Err(line.to_owned()),
            None => Err(t!("tmux.error.status", status = status).into()),
        },
    }
}

/// What the reading's command printed.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Table(TmuxTable),
    /// No `tmux` on the host.
    Missing,
    /// The terminal is now this user, and the login cannot see that user's
    /// sessions: not root, and without a `sudo` that asks for no password.
    Denied(TmuxUser),
    /// tmux would not list its sessions: what it said.
    Failed(String),
    /// Nothing we know: not a shell that runs `sh` (cmd.exe).
    Unsupported,
}

/// Whether tmux `said` that no session has been started since the host
/// booted, or since the last one ended: no server, so no sessions. A server
/// it may not talk to is no such thing.
fn no_server(said: &str) -> bool {
    [
        "no server running",
        "error connecting to",
        "failed to connect to server",
    ]
    .iter()
    .any(|words| said.contains(words))
        && !said.contains("Permission denied")
}

pub fn parse(output: &str) -> Parsed {
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current = None;
    let mut status = None;
    for line in output.lines() {
        if let Some(code) = line.strip_prefix("@@status") {
            status = code.trim().parse::<i32>().ok();
            current = None;
        } else if let Some(name) = line.strip_prefix("@@") {
            current = Some(name.trim());
            sections.entry(name.trim()).or_default();
        } else if let Some(name) = current {
            sections.entry(name).or_default().push(line);
        }
    }
    if sections.contains_key("missing") {
        return Parsed::Missing;
    }
    let user = sections
        .get("user")
        .and_then(|lines| lines.first())
        .and_then(|line| user(line));
    if sections.contains_key("denied") {
        return user.map_or(Parsed::Unsupported, Parsed::Denied);
    }
    let (Some(lines), Some(status)) = (sections.get("sessions"), status) else {
        return Parsed::Unsupported;
    };
    let section = |name: &str| sections.get(name).map(Vec::as_slice).unwrap_or_default();
    let first = |name: &str| {
        section(name)
            .iter()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
    };
    let sessions = if status == 0 {
        lines.iter().filter_map(|line| session(line)).collect()
    } else {
        let said = lines.join("\n");
        if !no_server(&said) {
            return Parsed::Failed(match first("sessions") {
                Some(line) => line.to_owned(),
                None => t!("tmux.error.status", status = status).into(),
            });
        }
        Vec::new()
    };
    let tty = first("tty").map(|tty| format!("/dev/{tty}"));
    let current = tty.as_deref().and_then(|tty| {
        section("clients").iter().find_map(|line| {
            let (client, id) = line.trim().split_once(' ')?;
            (client == tty).then(|| id.trim().to_owned())
        })
    });
    Parsed::Table(TmuxTable {
        version: first("version").unwrap_or("tmux").to_owned(),
        sessions,
        user,
        tty,
        current,
    })
}

/// The `@@user` line: uid and name, which may be missing.
fn user(line: &str) -> Option<TmuxUser> {
    let (uid, name) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    Some(TmuxUser {
        uid: uid.parse().ok()?,
        name: if name.is_empty() { uid } else { name }.to_owned(),
    })
}

/// A line of `list-sessions`: id, clients, windows, name and folder, by
/// `:`. A name never has one (tmux makes it `_`); a folder may.
fn session(line: &str) -> Option<TmuxSession> {
    let mut fields = line.splitn(5, ':');
    let id = fields.next()?;
    if !valid_id(id) {
        return None;
    }
    Some(TmuxSession {
        id: id.to_owned(),
        attached: fields.next()?.trim().parse().ok()?,
        windows: fields.next()?.trim().parse().ok()?,
        name: fields.next()?.to_owned(),
        path: fields.next().unwrap_or_default().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const READING: &str = "\
@@version
tmux 3.2a
@@tty
pts/3
@@clients
/dev/pts/5 $2
/dev/pts/3 $1
@@sessions
$1:2:3:test:/root
$2:1:1:work:/srv/a:b
$3:0:1:my job:/home/alice
@@status 0
";

    fn table(output: &str) -> TmuxTable {
        match parse(output) {
            Parsed::Table(table) => table,
            other => panic!("not a table: {other:?}"),
        }
    }

    #[test]
    fn a_reading_gives_the_sessions_and_the_one_the_terminal_is_in() {
        let read = table(READING);
        assert_eq!(read.version, "tmux 3.2a");
        assert_eq!(read.tty.as_deref(), Some("/dev/pts/3"));
        assert_eq!(read.current.as_deref(), Some("$1"));
        assert_eq!(read.client(), Some("/dev/pts/3"));
        assert_eq!(
            read.sessions,
            [
                TmuxSession {
                    id: "$1".into(),
                    name: "test".into(),
                    attached: 2,
                    windows: 3,
                    path: "/root".into(),
                },
                TmuxSession {
                    id: "$2".into(),
                    name: "work".into(),
                    attached: 1,
                    windows: 1,
                    // A folder may have a colon in it.
                    path: "/srv/a:b".into(),
                },
                TmuxSession {
                    id: "$3".into(),
                    name: "my job".into(),
                    attached: 0,
                    windows: 1,
                    path: "/home/alice".into(),
                },
            ]
        );
    }

    #[test]
    fn a_terminal_not_in_tmux_or_not_found_has_no_session() {
        // Its tty, but no client there.
        let outside = table(&READING.replace("pts/3\n@@clients", "pts/9\n@@clients"));
        assert_eq!(outside.tty.as_deref(), Some("/dev/pts/9"));
        assert_eq!(outside.current, None);
        assert_eq!(outside.client(), None);
        // No tty found: no `sshd` up from the command, or no `ps`.
        let unknown = table(&READING.replace("@@tty\npts/3\n", "@@tty\n"));
        assert_eq!((unknown.tty, unknown.current), (None, None));
    }

    #[test]
    fn no_server_is_no_sessions_and_another_complaint_is_a_failure() {
        for said in [
            "no server running on /tmp/tmux-0/default",
            "error connecting to /tmp/tmux-1000/default (No such file or directory)",
        ] {
            let empty = table(&format!(
                "@@version\ntmux 3.4\n@@tty\npts/0\n@@clients\n@@sessions\n{said}\n@@status 1\n"
            ));
            assert!(empty.sessions.is_empty(), "{said}");
            assert_eq!(empty.current, None);
        }
        assert_eq!(
            parse(
                "@@version\ntmux 3.4\n@@tty\n@@clients\n@@sessions\n\
                 tmux: need UTF-8 locale (LC_CTYPE) but have ANSI_X3.4-1968\n@@status 1\n"
            ),
            Parsed::Failed("tmux: need UTF-8 locale (LC_CTYPE) but have ANSI_X3.4-1968".into())
        );
        assert_eq!(parse("@@missing\n"), Parsed::Missing);
        assert_eq!(parse(""), Parsed::Unsupported);
        assert_eq!(parse("'sh' is not recognized"), Parsed::Unsupported);
    }

    #[test]
    fn commands_name_sessions_by_id_and_refuse_what_is_not_one() {
        assert_eq!(
            switch_command("/dev/pts/3", "$2", None).as_deref(),
            Some(
                "sh -c 'export PATH=$PATH:/usr/local/bin:/opt/homebrew/bin; \
                 tmux switch-client -c /dev/pts/3 -t \\$2 2>&1; echo @@status $?'"
            )
        );
        assert!(
            rename_command("$3", "train", None)
                .unwrap()
                .contains("tmux rename-session -t \\$3 train 2>&1")
        );
        assert!(
            kill_command("$3", None)
                .unwrap()
                .contains("tmux kill-session -t \\$3 2>&1")
        );
        assert!(
            detach_command("/dev/pts/3", None)
                .unwrap()
                .contains("tmux detach-client -t /dev/pts/3 2>&1")
        );
        assert!(
            new_command(Some("build"), "/dev/pts/3", None)
                .unwrap()
                .contains("tmux new-session -d -s build -P")
        );
        assert!(
            new_command(None, "/dev/pts/3", None)
                .unwrap()
                .contains("tmux new-session -d -P")
        );
        assert_eq!(switch_command("/dev/pts/3", "work", None), None);
        assert_eq!(switch_command("pts/3", "$2", None), None);
        assert_eq!(rename_command("$3", "my job", None), None);
        assert_eq!(rename_command("$3", "a;reboot", None), None);
        assert_eq!(kill_command("$3;reboot", None), None);
        assert_eq!(new_command(Some("a b"), "/dev/pts/3", None), None);
        assert_eq!(detach_command("/dev/pts/3;x", None), None);
    }

    #[test]
    fn what_is_typed_names_a_session_as_a_shell_reads_it() {
        let session = |id: &str, name: &str| TmuxSession {
            id: id.into(),
            name: name.into(),
            attached: 0,
            windows: 1,
            path: String::new(),
        };
        assert_eq!(attach_typed(&session("$2", "work")), "tmux attach -t work");
        assert_eq!(
            attach_typed(&session("$3", "my job")),
            "tmux attach -t '$3'"
        );
        assert_eq!(new_typed(Some("build")), "tmux new -s build");
        assert_eq!(new_typed(None), "tmux new");
    }

    #[test]
    fn done_says_why_not() {
        assert_eq!(done("@@status 0\n"), Ok(()));
        assert_eq!(
            done("can't find session: $9\n@@status 1\n"),
            Err("can't find session: $9".into())
        );
        assert_eq!(done("@@status 1\n"), Err("tmux 返回 1".into()));
        assert_eq!(done(""), Err("主机没有回答".into()));
    }

    #[test]
    fn the_commands_are_one_line_sh_reads_whatever_the_login_shell() {
        let commands = [
            command(),
            switch_command("/dev/pts/3", "$2", None).unwrap(),
            new_command(Some("build"), "/dev/pts/3", None).unwrap(),
            new_command(None, "/dev/pts/3", None).unwrap(),
            detach_command("/dev/pts/3", None).unwrap(),
            rename_command("$3", "train", None).unwrap(),
            kill_command("$3", None).unwrap(),
            new_command(Some("build"), "/dev/pts/3", Some(0)).unwrap(),
            kill_command("$3", Some(1000)).unwrap(),
        ];
        for command in commands {
            assert!(!command.contains('\n'), "{command}");
            assert_eq!(command.matches('\'').count(), 2, "{command}");
            assert!(!command.contains('!'), "{command}");
            assert!(!command.contains("\\\\"), "{command}");
            #[cfg(unix)]
            assert!(crate::testing::sh_accepts(script(&command)), "{command}");
        }
    }

    #[cfg(unix)]
    fn script(command: &str) -> &str {
        command
            .strip_prefix("sh -c '")
            .and_then(|rest| rest.strip_suffix('\''))
            .unwrap()
    }

    /// The reading, run by this machine's `sh` with `tmux` and `ps` stood
    /// in for: up from the script to `sshd` (4000, two steps up), the
    /// terminal its child with a tty, and that tty's client.
    #[cfg(unix)]
    #[test]
    fn the_script_finds_the_terminal_and_its_session() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp dir");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let tool = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool(
            "ps",
            "case \"$*\" in\n\
             \"-o comm= -p 4000\") echo sshd;;\n\
             \"-o comm= -p \"*) echo bash;;\n\
             \"-o ppid= -p 3999\") echo \" 4000\";;\n\
             \"-o ppid= -p \"*) echo \" 3999\";;\n\
             \"-A -o pid= -o ppid= -o uid= -o tty= -o stat= -o comm=\") printf '%s\\n' \"4000 1 $(id -u) ? S sshd\" \"4001 4000 $(id -u) pts/3 Ss bash\" \"4002 4001 $(id -u) pts/3 S+ tmux:\" \"4101 4100 $(id -u) pts/4 Ss+ bash\";;\n\
             *) exit 2;;\n\
             esac\n",
        );
        tool(
            "tmux",
            "case \"$*\" in\n\
             -V) echo \"tmux 3.2a\";;\n\
             \"-u list-clients -F #{client_tty} #{session_id}\") printf '%s\\n' \"/dev/pts/4 \\$2\" \"/dev/pts/3 \\$1\";;\n\
             \"-u list-sessions -F #{session_id}:#{session_attached}:#{session_windows}:#{session_name}:#{session_path}\") \
             printf '%s\\n' \"\\$1:1:2:test:/root\" \"\\$2:1:1:work:/root\";;\n\
             *) exit 2;;\n\
             esac\n",
        );
        // Only the stand-ins and the tools the script itself needs, so a
        // real `tmux` on this machine is not found once the stand-in goes.
        for name in ["sh", "awk", "tr", "id", "cat", "sed", "grep", "getent"] {
            let real = ["/usr/bin", "/bin"]
                .iter()
                .map(|dir| std::path::Path::new(dir).join(name))
                .find(|path| path.exists())
                .unwrap_or_else(|| panic!("{name} on this machine"));
            std::os::unix::fs::symlink(real, bin.join(name)).unwrap();
        }
        let path = bin.display().to_string();
        let output = crate::testing::sh(script(&command()), Some(&path));
        let output = String::from_utf8(output.stdout).unwrap();
        let read = table(&output);
        assert_eq!(read.version, "tmux 3.2a", "{output}");
        assert_eq!(read.tty.as_deref(), Some("/dev/pts/3"), "{output}");
        assert_eq!(read.current.as_deref(), Some("$1"), "{output}");
        assert_eq!(read.names(), ["test", "work"]);

        // No tmux.
        std::fs::remove_file(bin.join("tmux")).unwrap();
        let output = crate::testing::sh(script(&command()), Some(&path));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "@@missing\n");
    }

    /// The seat of the terminal among `processes`, `ps` lines or `/proc`'s,
    /// the connection's `sshd` being 100.
    #[cfg(unix)]
    fn seat(processes: &str) -> String {
        let root = tempfile::tempdir().expect("temp dir");
        let file = root.path().join("processes");
        std::fs::write(&file, processes).unwrap();
        let awk = double_quoted(&SEAT_AWK.trim().replace('\n', " "));
        let output = crate::testing::sh(
            &format!("cat {} | awk -v p=100 {awk}", file.display()),
            None,
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    }

    #[cfg(unix)]
    #[test]
    fn the_seat_is_the_user_the_terminal_is_now() {
        // The command's own shell has no tty; another connection's is not
        // the terminal's.
        let login = "\
    1     0     0 ?        Ss   systemd
  100     1  1000 ?        S    sshd-session
  101   100  1000 pts/0    Ss   bash
  102   100  1000 ?        Ss   sh
  900     1  1000 pts/9    Ss+  zsh
";
        let with = |more: &str| seat(&format!("{login}{more}"));
        assert_eq!(with(""), "1000 pts/0");
        assert_eq!(with("  110   101  1000 pts/0    S+   vim\n"), "1000 pts/0");
        assert_eq!(
            with("  110   101  1000 pts/0    S+   tmux: client\n"),
            "1000 pts/0"
        );
        // `su - bob`, on the same tty: at its prompt, then in tmux.
        let su = "  110   101     0 pts/0    S    su\n  111   110  1001 pts/0    S+   bash\n";
        assert_eq!(with(su), "1001 pts/0");
        assert_eq!(
            with(&format!(
                "{}  120   111  1001 pts/0    S+   tmux: client\n",
                su.replace("S+ ", "S  ")
            )),
            "1001 pts/0"
        );
        // `sudo -i` on a tty of its own, then in tmux there.
        let sudo = "  110   101     0 pts/0    S+   sudo\n  111   110     0 pts/1    Ss   sudo\n";
        assert_eq!(
            with(&format!("{sudo}  112   111     0 pts/1    S+   bash\n")),
            "0 pts/1"
        );
        assert_eq!(
            with(&format!(
                "{sudo}  112   111     0 pts/1    S    bash\n  113   112     0 pts/1    S+   tmux: client\n"
            )),
            "0 pts/1"
        );
        // A program run with `sudo` leaves the terminal its user, one
        // stopped or in the background too.
        assert_eq!(
            with(&format!("{sudo}  112   111     0 pts/1    S+   vim\n")),
            "1000 pts/0"
        );
        assert_eq!(
            with("  110   101     0 pts/0    T    su\n  111   110  1001 pts/0    T    bash\n"),
            "1000 pts/0"
        );
        // A Mac's names and ttys.
        assert_eq!(
            seat(
                "  100     1     0 ??       Ss   /usr/sbin/sshd\n\
                 \x20 101   100   501 ttys001  Ss   -zsh\n\
                 \x20 102   101     0 ttys001  S    sudo\n\
                 \x20 103   102     0 ttys001  S+   /bin/sh\n"
            ),
            "0 ttys001"
        );
        // No terminal on the connection.
        assert_eq!(seat("  100     1     0 ?        S    sshd\n"), "");
    }

    /// Where `ps` says too little (BusyBox's), from `/proc`.
    #[cfg(unix)]
    #[test]
    fn the_seat_is_found_in_proc_too() {
        assert_eq!(
            seat(
                "100 (sshd) S 1 100 100 0 -1 4194560 0\n\
                 101 (ash) S 100 101 101 34816 110 4194560 0\n\
                 110 (su) S 101 110 101 34816 110 4194560 0\n\
                 111 (tmux: client (x) S 110 110 101 34816 110 4194560 0\n\
                 /proc/100/status:Uid:\t0\t0\t0\t0\n\
                 /proc/101/status:Uid:\t0\t0\t0\t0\n\
                 /proc/110/status:Uid:\t1000\t0\t0\t0\n\
                 /proc/111/status:Uid:\t1000\t1000\t1000\t1000\n"
            ),
            "1000 pts/0"
        );
        // pts/300.
        assert_eq!(
            seat("101 (ash) S 100 101 101 1083436 101 0\n/proc/101/status:Uid:\t0\t0\t0\t0\n"),
            "0 pts/300"
        );
    }

    #[test]
    fn another_users_sessions_say_whose_or_that_they_cannot_be_seen() {
        let read = table(&format!("@@user\n0 root\n{READING}"));
        let root = TmuxUser {
            uid: 0,
            name: "root".into(),
        };
        assert_eq!((read.uid(), read.user.as_ref()), (Some(0), Some(&root)));
        assert_eq!(table(READING).user, None);
        assert_eq!(parse("@@user\n0 root\n@@denied\n"), Parsed::Denied(root));
        // One the host has no name for.
        assert_eq!(
            parse("@@user\n1005 \n@@denied\n"),
            Parsed::Denied(TmuxUser {
                uid: 1005,
                name: "1005".into()
            })
        );
        // A server it may not talk to is not no server.
        assert_eq!(
            parse(
                "@@version\ntmux 3.4\n@@sessions\n\
                 error connecting to /tmp/tmux-0/default (Permission denied)\n@@status 1\n"
            ),
            Parsed::Failed("error connecting to /tmp/tmux-0/default (Permission denied)".into())
        );
    }

    /// Run by this machine's `sh`, `tmux`, `id` and `sudo` saying what they
    /// were given.
    #[cfg(unix)]
    #[test]
    fn a_command_runs_as_the_user_it_is_for() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp dir");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let tool = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool("tmux", "echo \"tmux $*\"\n");
        tool("sudo", "echo \"sudo $1 $2 $3 ${4##*/} $5\"\n");
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let run = |login: &str, user: Option<u32>| {
            tool("id", &format!("echo {login}\n"));
            let output =
                crate::testing::sh(script(&kill_command("$3", user).unwrap()), Some(&path));
            String::from_utf8(output.stdout).unwrap()
        };
        let own = "tmux kill-session -t $3\n@@status 0\n";
        assert_eq!(run("1000", None), own);
        assert_eq!(run("1000", Some(1000)), own);
        assert_eq!(
            run("0", Some(1000)),
            "tmux -S /tmp/tmux-1000/default kill-session -t $3\n@@status 0\n"
        );
        assert_eq!(
            run("1000", Some(0)),
            "sudo -n -u #0 tmux kill-session\n@@status 0\n"
        );
    }
}
