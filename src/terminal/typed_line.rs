//! What is being typed on a terminal's input line, tracked from the
//! input itself, so a command the user ran can be kept in 历史命令's
//! 本机记录 even where the host's shell keeps none (a router's ash loses
//! its history when the connection drops).
//!
//! The tracking is a plain line editor's: text goes in at the cursor,
//! Backspace and the emacs keys take it out, Ctrl-C throws the line
//! away. What it cannot follow — ↑ recalling a command, Tab completing
//! one, a full-screen program — marks the line unknown, and the screen
//! is asked instead when Enter comes (see
//! [`super::terminal_view`]'s recording): the command as echoed there,
//! prompt stripped, is what ran. A password prompt echoes nothing, so
//! nothing of it is there to record, and a line typed at one is never
//! kept from the tracking either.

/// The line being typed, and what is known of it.
#[derive(Default)]
pub struct TypedLine {
    text: String,
    /// Where typing goes, a byte index into `text`.
    cursor: usize,
    /// The shell changed the line where the tracking could not follow
    /// (↑, Tab, …): `text` is not what Enter will run.
    unknown: bool,
    /// Typed at a prompt that does not echo (a password): never kept.
    secret: bool,
    /// The lines of a command not finished yet (a trailing `\`, an open
    /// quote), joined with `\n`, waiting for the rest.
    pending: String,
}

impl TypedLine {
    /// The line as tracked, when it is known and may be kept.
    pub fn known(&self) -> Option<&str> {
        (!self.unknown && !self.secret).then_some(self.text.as_str())
    }

    /// Whether the line was typed at a prompt that does not echo.
    pub fn secret(&self) -> bool {
        self.secret
    }

    /// The prompt the line is being typed at does not echo, or echoes
    /// again: told from the screen as typing starts.
    pub fn set_secret(&mut self, secret: bool) {
        self.secret = secret;
    }

    /// Text typed or pasted into the line, at the cursor. Control
    /// characters in it are the keys they are.
    pub fn insert(&mut self, text: &str) {
        for character in text.chars() {
            match character {
                '\t' => self.unknown = true,
                character if character.is_control() => {}
                character => {
                    self.text.insert(self.cursor, character);
                    self.cursor += character.len_utf8();
                }
            }
        }
    }

    /// A command put on the line whole (历史命令, 命令片段), in place of
    /// what is typed there with `replace`, else at the cursor.
    pub fn put(&mut self, command: &str, replace: bool) {
        if replace {
            self.text.clear();
            self.cursor = 0;
            self.unknown = false;
        }
        // As a paste: its line breaks are part of the command, put there
        // by a bracketed paste.
        for character in command.chars() {
            if character == '\n' || !character.is_control() {
                self.text.insert(self.cursor, character);
                self.cursor += character.len_utf8();
            }
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let before = self.text[..self.cursor]
                .char_indices()
                .next_back()
                .map_or(0, |(index, _)| index);
            self.text.drain(before..self.cursor);
            self.cursor = before;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            let after = self.text[self.cursor..]
                .char_indices()
                .nth(1)
                .map_or(self.text.len(), |(index, _)| self.cursor + index);
            self.text.drain(self.cursor..after);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
    }

    pub fn right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor = self.text[self.cursor..]
                .char_indices()
                .nth(1)
                .map_or(self.text.len(), |(index, _)| self.cursor + index);
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    /// Ctrl-U: everything before the cursor away.
    pub fn kill_before(&mut self) {
        self.text.drain(..self.cursor);
        self.cursor = 0;
        self.unknown = false;
    }

    /// Ctrl-K: everything from the cursor away.
    pub fn kill_after(&mut self) {
        self.text.truncate(self.cursor);
    }

    /// Ctrl-W: the word before the cursor away, its trailing spaces too.
    pub fn kill_word_before(&mut self) {
        let before = word_before(&self.text[..self.cursor]);
        self.text.drain(before..self.cursor);
        self.cursor = before;
    }

    /// Alt-D: the word from the cursor away.
    pub fn kill_word_after(&mut self) {
        let after = self.cursor + word_after(&self.text[self.cursor..]);
        self.text.drain(self.cursor..after);
    }

    pub fn word_left(&mut self) {
        self.cursor = word_before(&self.text[..self.cursor]);
    }

    pub fn word_right(&mut self) {
        self.cursor += word_after(&self.text[self.cursor..]);
    }

    /// The shell changed the line where the tracking could not follow:
    /// ↑ and ↓ recalling, Tab completing, reverse search.
    pub fn mark_unknown(&mut self) {
        self.unknown = true;
    }

    /// Ctrl-C, or the terminal starting over: the line is thrown away,
    /// and a command left unfinished with it.
    pub fn discard(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.unknown = false;
        self.secret = false;
        self.pending.clear();
    }

    /// Enter: the command the line holds, with any lines left unfinished
    /// before it, or `None` while it is still unfinished (a trailing
    /// `\`, an open quote), kept for the next line, and for a line that
    /// may not be kept or holds nothing. `screen` is the command as the
    /// screen echoes it, prompt stripped, when the screen shows one:
    /// that is what ran, whatever the tracking made of it. A line typed
    /// at a prompt that does not echo is never kept, screen or not.
    pub fn submit(&mut self, screen: Option<&str>) -> Option<String> {
        let line = match screen {
            Some(command) if !command.trim().is_empty() => command.trim().to_owned(),
            _ => self.known().unwrap_or_default().trim().to_owned(),
        };
        let secret = self.secret;
        self.text.clear();
        self.cursor = 0;
        self.unknown = false;
        self.secret = false;
        if secret || line.is_empty() {
            self.pending.clear();
            return None;
        }
        if unfinished(&line) {
            if !self.pending.is_empty() {
                self.pending.push('\n');
            }
            self.pending.push_str(&line);
            return None;
        }
        if self.pending.is_empty() {
            Some(line)
        } else {
            let command = format!("{}\n{line}", self.pending);
            self.pending.clear();
            Some(command)
        }
    }
}

/// Where the word before the end of `text` starts: trailing spaces, then
/// the word, as Ctrl-W takes them.
fn word_before(text: &str) -> usize {
    let trimmed = text.trim_end_matches(' ');
    trimmed
        .rfind(' ')
        .map_or(0, |space| space + 1)
        .min(trimmed.len())
}

/// How far the word at the start of `text` reaches: spaces, then the
/// word, as Alt-D and Alt-F take them.
fn word_after(text: &str) -> usize {
    let mut at = 0;
    for character in text.chars() {
        if character != ' ' {
            break;
        }
        at += 1;
    }
    for character in text[at..].chars() {
        if character == ' ' {
            break;
        }
        at += character.len_utf8();
    }
    at
}

/// Whether the shell waits for more of the command: a trailing `\` (an
/// odd number of them), or a quote left open.
fn unfinished(line: &str) -> bool {
    let backslashes = line.bytes().rev().take_while(|byte| *byte == b'\\').count();
    if backslashes % 2 == 1 {
        return true;
    }
    let (mut single, mut double, mut escaped) = (false, false, false);
    for character in line.chars() {
        match character {
            _ if escaped => escaped = false,
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            _ => {}
        }
    }
    single || double
}

/// Whether the line on screen is a prompt that does not echo what is
/// typed at it: it asks for a password, a passphrase or a code, in the
/// words such prompts use. The screen is the only sign there is: the
/// host turning echo off never reaches the terminal.
pub fn asks_secret(line: &str) -> bool {
    let line = line.to_lowercase();
    [
        "password",
        "passphrase",
        "passcode",
        "verification code",
        "one-time code",
        "otp",
        "密码",
        "口令",
        "验证码",
    ]
    .iter()
    .any(|word| line.contains(word))
}

#[cfg(test)]
mod tests {
    use super::{TypedLine, asks_secret};

    fn typed(text: &str) -> TypedLine {
        let mut line = TypedLine::default();
        line.insert(text);
        line
    }

    #[test]
    fn typing_and_editing_make_the_command() {
        let mut line = typed("git statsu");
        line.backspace();
        line.backspace();
        line.insert("us");
        assert_eq!(line.submit(None).as_deref(), Some("git status"));

        let mut line = typed("ls /tmp");
        line.home();
        line.insert("sudo ");
        line.end();
        line.kill_word_before();
        line.insert("/var");
        assert_eq!(line.submit(None).as_deref(), Some("sudo ls /var"));

        let mut line = typed("echo one two");
        line.word_left();
        line.kill_word_after();
        assert_eq!(line.submit(None).as_deref(), Some("echo one"));
    }

    #[test]
    fn ctrl_c_and_ctrl_u_throw_the_line_away() {
        let mut line = typed("rm -rf /");
        line.discard();
        assert_eq!(line.submit(None), None);

        let mut line = typed("half typed");
        line.kill_before();
        line.insert("ls");
        assert_eq!(line.submit(None).as_deref(), Some("ls"));
    }

    #[test]
    fn the_screen_says_what_recall_and_completion_made_of_it() {
        // ↑ recalled a command the tracking never saw typed.
        let mut line = TypedLine::default();
        line.mark_unknown();
        assert_eq!(
            line.submit(Some("killall nndesk-server")).as_deref(),
            Some("killall nndesk-server")
        );
        // Tab completed it; without the screen it is not kept as typed.
        let mut line = typed("cat /etc/host");
        line.insert("\t");
        assert_eq!(line.submit(None), None);
        let mut line = typed("cat /etc/host");
        line.insert("\t");
        assert_eq!(
            line.submit(Some("cat /etc/hosts")).as_deref(),
            Some("cat /etc/hosts")
        );
    }

    #[test]
    fn a_password_prompt_keeps_nothing() {
        let mut line = TypedLine::default();
        line.set_secret(true);
        line.insert("hunter2");
        assert_eq!(line.submit(None), None);
        // Not even if the screen somehow showed it.
        let mut line = TypedLine::default();
        line.set_secret(true);
        line.insert("hunter2");
        assert_eq!(line.submit(Some("hunter2")), None);
        // The next line is a command again.
        line.insert("ls");
        assert_eq!(line.submit(None).as_deref(), Some("ls"));

        assert!(asks_secret("[sudo] password for lian:"));
        assert!(asks_secret("root@OWRT's password:"));
        assert!(asks_secret(
            "Enter passphrase for key '/home/me/.ssh/id_ed25519':"
        ));
        assert!(asks_secret("请输入密码："));
        assert!(!asks_secret("root@OWRT:~# "));
        assert!(!asks_secret(
            "Are you sure you want to continue connecting (yes/no)?"
        ));
    }

    #[test]
    fn an_unfinished_command_waits_for_its_rest() {
        let mut line = typed("for f in *; do \\");
        assert_eq!(line.submit(None), None);
        line.insert("echo $f; done");
        assert_eq!(
            line.submit(None).as_deref(),
            Some("for f in *; do \\\necho $f; done")
        );

        let mut line = typed("echo 'one");
        assert_eq!(line.submit(None), None);
        line.insert("two'");
        assert_eq!(line.submit(None).as_deref(), Some("echo 'one\ntwo'"));
    }

    #[test]
    fn a_command_put_on_the_line_is_what_enter_runs() {
        let mut line = typed("half");
        line.put("uptime", true);
        assert_eq!(line.submit(None).as_deref(), Some("uptime"));

        let mut line = TypedLine::default();
        line.put("cd /tmp\nls", false);
        assert_eq!(line.submit(None).as_deref(), Some("cd /tmp\nls"));
    }
}
