//! WindTerm-style semantic coloring: a small shell tokenizer that colors
//! a logical line by what each token is — prompt, command, option, path,
//! address, number, string — instead of by keyword rules.
//!
//! Only the display changes, as with keyword highlighting: the spans are
//! painted over cells whose foreground is still the default, so colors a
//! program sent itself (a log's `INFO`/`WARN`, `ls` colors) stay, and
//! copied text is untouched. Lines without a prompt are output: only
//! generic tokens (addresses, paths, dates, numbers, `key=value`) are
//! colored there, never a plain word as if it were a command.

use std::ops::Range;

use super::highlight::HighlightColor;

/// Mid-tone colors that read on the default light terminal and the
/// default dark one alike, in the spirit of the keyword presets.
pub const PROMPT: HighlightColor = HighlightColor::from_rgb(0x1f9d63);
pub const COMMAND: HighlightColor = HighlightColor::from_rgb(0x7c3aed);
pub const OPTION: HighlightColor = HighlightColor::from_rgb(0xd97706);
pub const PATH: HighlightColor = HighlightColor::from_rgb(0x2f9e44);
pub const ADDRESS: HighlightColor = HighlightColor::from_rgb(0x0891b2);
pub const NUMBER: HighlightColor = HighlightColor::from_rgb(0x2563eb);
pub const STRING: HighlightColor = HighlightColor::from_rgb(0xc026d3);
pub const VARIABLE: HighlightColor = HighlightColor::from_rgb(0xdb2777);
pub const OPERATOR: HighlightColor = HighlightColor::from_rgb(0xe11d48);
pub const KEYWORD: HighlightColor = HighlightColor::from_rgb(0x4f46e5);
pub const COMMENT: HighlightColor = HighlightColor::from_rgb(0x808a94);
pub const NAME: HighlightColor = HighlightColor::from_rgb(0x0d9488);
pub const VALUE: HighlightColor = HighlightColor::from_rgb(0x2f9e44);
pub const DATETIME: HighlightColor = HighlightColor::from_rgb(0xb45309);

type Span = (Range<usize>, HighlightColor);

/// The semantic spans of one logical line, in order, never overlapping.
pub fn semantic_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    match prompt_end(text) {
        Some(end) => {
            spans.push((0..end, PROMPT));
            tokenize(text, end, true, &mut spans);
        }
        None => tokenize(text, 0, false, &mut spans),
    }
    spans
}

/// The command a line holds after its prompt, when it has one: what
/// 历史命令's 本机记录 keeps of a line the screen echoes.
pub fn command_of_line(text: &str) -> Option<&str> {
    prompt_end(text).map(|end| text[end..].trim_start())
}

/// Where the prompt at the start of `text` ends, if the line has one.
/// Conservative on purpose: a log line must not pass for a prompt, so a
/// Unix prompt needs `user@host` (optionally bracketed, with a path) and
/// a `#`, `$` or `%` followed by a space or the end of the line.
fn prompt_end(text: &str) -> Option<usize> {
    // PowerShell: `PS C:\Users\lian> `.
    if let Some(rest) = text.strip_prefix("PS ") {
        if let Some(at) = rest.find("> ") {
            let path = &rest[..at];
            if !path.is_empty() && !path.contains(['<', '|', ';']) {
                return Some(3 + at + 1);
            }
        }
        if rest.ends_with('>') && rest.len() > 1 {
            return Some(text.len());
        }
        return None;
    }
    // cmd: `C:\Users\lian>` or a UNC path.
    if is_windows_path_start(text) {
        if let Some(at) = text.find('>') {
            let path = &text[..at];
            if !path.contains(['<', '|', ';', '"']) {
                return Some(at + 1);
            }
        }
        return None;
    }
    // Unix: `[user@host path]$ `, `user@host:path# `, `user@host % `.
    let bytes = text.as_bytes();
    let limit = text.len().min(160);
    for at in 0..limit {
        let byte = bytes[at];
        if !matches!(byte, b'#' | b'$' | b'%') {
            continue;
        }
        let after = at + 1;
        if after < text.len() && bytes[after] != b' ' {
            continue;
        }
        let head = &text[..at];
        let head = head.strip_prefix('[').unwrap_or(head);
        let head = head.strip_suffix(']').unwrap_or(head);
        // `user@host`, then optionally `:path` or ` path`.
        let Some((user, rest)) = head.split_once('@') else {
            continue;
        };
        if user.is_empty()
            || !user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
        {
            continue;
        }
        let host_end = rest.find([':', ' ', '\t']).unwrap_or(rest.len());
        let host = &rest[..host_end];
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            continue;
        }
        // Whatever follows the host is a path: no shell metacharacters,
        // which a command or a log line would have.
        let tail = &rest[host_end..];
        if tail.contains([';', '|', '&', '<', '>', '(', ')', '=', '\'', '"']) {
            continue;
        }
        return Some(after);
    }
    None
}

fn is_windows_path_start(text: &str) -> bool {
    let bytes = text.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || text.starts_with("\\\\")
}

/// Enumeration words a setting takes, colored as values on a command
/// line (see `color_word`).
const VALUE_WORDS: &[&str] = &[
    "open", "closed", "true", "false", "yes", "no", "on", "off", "enabled", "disabled", "enable",
    "disable", "auto", "none", "all", "debug", "info", "warn", "warning", "error", "always",
    "never", "only", "full", "read", "write", "readonly", "public", "private",
];

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "function", "in", "select", "time", "coproc",
];

/// Words that prefix a command without being it: what follows is still
/// the command (after any options or assignments of their own).
const PREFIXES: &[&str] = &[
    "sudo", "doas", "env", "nice", "nohup", "command", "builtin", "exec", "xargs", "stdbuf",
    "setsid", "ionice", "chrt", "taskset",
];

/// Tokenize `text[from..]`. With `command_line`, the first word and the
/// word after each separator are commands; without it, the line is
/// output and only generic tokens are colored.
fn tokenize(text: &str, from: usize, command_line: bool, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut at = from;
    let mut expect_command = command_line;
    // After a redirection the next word is a file, whatever it looks like.
    let mut expect_path = false;
    while at < text.len() {
        let byte = bytes[at];
        if byte == b' ' || byte == b'\t' {
            at += 1;
            continue;
        }
        if command_line && byte == b'#' {
            spans.push((at..text.len(), COMMENT));
            return;
        }
        // Separators and redirections.
        if command_line && matches!(byte, b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')') {
            let start = at;
            while at < text.len() && matches!(bytes[at], b';' | b'|' | b'&' | b'<' | b'>') {
                at += 1;
            }
            if at == start {
                at += 1; // a lone parenthesis
            }
            spans.push((start..at, OPERATOR));
            let operator = &text[start..at];
            expect_path = operator.contains(['<', '>']);
            expect_command = !expect_path;
            continue;
        }
        // A quoted string standing alone.
        if byte == b'\'' || byte == b'"' {
            let end = quoted_end(text, at);
            spans.push((at..end, STRING));
            at = end;
            expect_command = false;
            expect_path = false;
            continue;
        }
        // A variable or command substitution standing alone.
        if byte == b'$'
            && let Some(end) = variable_end(text, at)
        {
            spans.push((at..end, VARIABLE));
            at = end;
            expect_command = false;
            expect_path = false;
            continue;
        }
        let end = word_end(text, at, command_line);
        if end == at {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let word = &text[at..end];
        if expect_path {
            spans.push((at..end, PATH));
            expect_path = false;
            at = end;
            continue;
        }
        if command_line && expect_command {
            if KEYWORDS.contains(&word) {
                spans.push((at..end, KEYWORD));
                // `then`/`do`/`else` are followed by a command; `fi` and
                // friends are not, but a separator resets this anyway.
                expect_command = matches!(
                    word,
                    "then" | "do" | "else" | "elif" | "if" | "while" | "until" | "time"
                );
                at = end;
                continue;
            }
            if PREFIXES.contains(&word) {
                spans.push((at..end, KEYWORD));
                at = end;
                continue; // still expecting the command
            }
            if let Some(eq) = assignment_at(word) {
                color_assignment(text, at, end, eq, spans);
                at = end;
                continue; // `FOO=bar cmd`: still expecting the command
            }
            // The command itself. A path to it (`./run.sh`, `/bin/ls`)
            // is the command too, not a path argument.
            spans.push((at..end, COMMAND));
            expect_command = false;
            at = end;
            continue;
        }
        color_word(text, at, end, command_line, spans);
        at = end;
    }
}

/// Color one argument or output word by what it looks like. Plain words
/// get nothing: they keep the terminal's foreground.
fn color_word(text: &str, start: usize, end: usize, command_line: bool, spans: &mut Vec<Span>) {
    let word = &text[start..end];
    // `--opt=value` / `-o=value`: the option one color, the value by type.
    if is_option(word) {
        match word.find('=') {
            Some(eq) => {
                spans.push((start..start + eq, OPTION));
                spans.push((start + eq..start + eq + 1, OPERATOR));
                color_value(text, start + eq + 1, end, spans);
            }
            None => spans.push((start..end, OPTION)),
        }
        return;
    }
    if let Some(eq) = assignment_at(word) {
        color_assignment(text, start, end, eq, spans);
        return;
    }
    if let Some(color) = generic_color(word) {
        spans.push((start..end, color));
        return;
    }
    // A known enumeration value (`--registration-mode open`) takes the
    // value color; a plain argument (`--access-key fake-key`) does not,
    // so only words that read as a setting's value are listed. Command
    // lines only: the same word in output is just a word.
    if command_line && VALUE_WORDS.contains(&word) {
        spans.push((start..end, VALUE));
        return;
    }
    // A word with a variable or quotes inside: color those parts.
    color_embedded(text, start, end, spans);
}

/// The value half of `--opt=value` or `NAME=value`: by type when it has
/// one, the value color otherwise, as WindTerm shows `open` in
/// `--registration-mode open`.
fn color_value(text: &str, start: usize, end: usize, spans: &mut Vec<Span>) {
    if start >= end {
        return;
    }
    let word = &text[start..end];
    if (word.starts_with('\'') || word.starts_with('"')) && quoted_end(text, start) == end {
        spans.push((start..end, STRING));
        return;
    }
    if word.starts_with('$')
        && let Some(var_end) = variable_end(text, start)
        && var_end == end
    {
        spans.push((start..end, VARIABLE));
        return;
    }
    let color = generic_color(word).unwrap_or(VALUE);
    spans.push((start..end, color));
}

fn color_assignment(text: &str, start: usize, end: usize, eq: usize, spans: &mut Vec<Span>) {
    spans.push((start..start + eq, NAME));
    spans.push((start + eq..start + eq + 1, OPERATOR));
    color_value(text, start + eq + 1, end, spans);
}

/// `NAME=` at the start of `word`: where the `=` is, if it is one.
fn assignment_at(word: &str) -> Option<usize> {
    let eq = word.find('=')?;
    let name = &word[..eq];
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(eq)
}

fn is_option(word: &str) -> bool {
    if let Some(rest) = word.strip_prefix("--") {
        return rest.len() > 1 && rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    }
    if let Some(rest) = word.strip_prefix('-') {
        // `-rf`, `-oValue`, `-o=value`; not a negative number.
        return !rest.is_empty() && rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    }
    false
}

/// The color of a word that is recognizably an address, a path, a date,
/// a time or a number, wherever it appears.
fn generic_color(word: &str) -> Option<HighlightColor> {
    let trimmed = word.trim_end_matches([',', ';']);
    if is_url(trimmed) || is_address(trimmed) {
        return Some(ADDRESS);
    }
    if is_datetime(trimmed) {
        return Some(DATETIME);
    }
    if is_number(trimmed) {
        return Some(NUMBER);
    }
    if is_path(trimmed) {
        return Some(PATH);
    }
    None
}

fn is_url(word: &str) -> bool {
    word.split_once("://").is_some_and(|(scheme, rest)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !rest.is_empty()
    })
}

/// An IPv4 or MAC address, optionally with a port, an `[IPv6]:port`, or
/// a dotted host name with a port (`zeliu.goip.de:21116`).
fn is_address(word: &str) -> bool {
    if let Some(rest) = word.strip_prefix('[') {
        if let Some((inside, after)) = rest.split_once(']') {
            return inside.contains(':')
                && (after.is_empty() || after.strip_prefix(':').is_some_and(is_port));
        }
        return false;
    }
    let (host, port) = match word.rsplit_once(':') {
        Some((host, port)) if is_port(port) => (host, Some(port)),
        _ => (word, None),
    };
    if is_ipv4(host) {
        return true;
    }
    if port.is_some() {
        // `host.name:21116`, `localhost:8080`.
        return host == "localhost"
            || (host.contains('.')
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')));
    }
    // A MAC address.
    let parts: Vec<&str> = word.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit()))
}

fn is_port(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 5
        && text.chars().all(|c| c.is_ascii_digit())
        && text.parse::<u32>().is_ok_and(|port| port <= 65535)
}

fn is_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.chars().all(|c| c.is_ascii_digit())
                && part.parse::<u32>().is_ok_and(|n| n <= 255)
        })
}

/// `2026-12-22`, `08:58`, `08:58:02`, `2026/12/22`.
fn is_datetime(word: &str) -> bool {
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    for sep in ['-', '/'] {
        let parts: Vec<&str> = word.split(sep).collect();
        if parts.len() == 3 && digits(parts[0], 4) && digits(parts[1], 2) && digits(parts[2], 2) {
            return true;
        }
    }
    let parts: Vec<&str> = word.split(':').collect();
    (parts.len() == 2 || parts.len() == 3)
        && digits(parts[0], 2)
        && digits(parts[1], 2)
        && (parts.len() == 2 || digits(parts[2], 2))
}

/// A plain number, a size or duration (`39.4KB`, `2.31s`, `90%`), a hex
/// value, or a ratio (`2/5`).
fn is_number(word: &str) -> bool {
    if let Some(hex) = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some((a, b)) = word.split_once('/')
        && !a.is_empty()
        && !b.is_empty()
        && a.chars().all(|c| c.is_ascii_digit())
        && b.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    let mut chars = word.chars().peekable();
    let mut digits = 0;
    let mut dots = 0;
    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() {
            digits += 1;
            chars.next();
        } else if *c == '.' || *c == ',' || *c == '_' {
            dots += 1;
            chars.next();
        } else {
            break;
        }
    }
    if digits == 0 || dots > 1 {
        return false;
    }
    // A short unit after the number is part of it; a word is not.
    let unit: String = chars.collect();
    unit.len() <= 3 && unit.chars().all(|c| c.is_ascii_alphabetic() || c == '%')
}

fn is_path(word: &str) -> bool {
    if word.starts_with(['/', '~']) && word.len() > 1 {
        return true;
    }
    if word.starts_with("./") || word.starts_with("../") {
        return true;
    }
    if is_windows_path_start(word) || word.contains('\\') && word.contains('.') {
        return true;
    }
    // `etc/nndesk/data`, `var/log/app.log`: a slash between word parts.
    if word.contains('/')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '~' | '+'))
    {
        return true;
    }
    // A bare file name with a known extension.
    const EXTENSIONS: &[&str] = &[
        "log", "txt", "sh", "conf", "cfg", "ini", "json", "yml", "yaml", "toml", "pem", "key",
        "crt", "db", "sqlite", "tar", "gz", "zip", "exe", "dll", "so", "service", "socket",
        "timer", "md", "rs", "py", "html", "css", "js", "ts",
    ];
    word.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    })
}

/// Color the quoted and variable parts inside a word like
/// `prefix"$HOME/bin"suffix`.
fn color_embedded(text: &str, start: usize, end: usize, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut at = start;
    while at < end {
        match bytes[at] {
            b'\'' | b'"' => {
                let quoted = quoted_end(text, at).min(end);
                spans.push((at..quoted, STRING));
                at = quoted;
            }
            b'$' => match variable_end(text, at) {
                Some(var_end) if var_end <= end => {
                    spans.push((at..var_end, VARIABLE));
                    at = var_end;
                }
                _ => at += 1,
            },
            _ => at += 1,
        }
    }
}

/// The end of the quoted string starting at `at` (the quote itself), or
/// the end of the line when it never closes.
fn quoted_end(text: &str, at: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[at];
    let mut i = at + 1;
    while i < text.len() {
        if quote == b'"' && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    text.len()
}

/// The end of `$VAR`, `${...}`, `$(...)`, `$1`, `$@` starting at `at`.
fn variable_end(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let next = *bytes.get(at + 1)?;
    match next {
        b'{' | b'(' => {
            let close = if next == b'{' { b'}' } else { b')' };
            let mut depth = 0usize;
            let mut i = at + 1;
            while i < text.len() {
                if bytes[i] == next {
                    depth += 1;
                } else if bytes[i] == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                i += 1;
            }
            Some(text.len())
        }
        b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
            let mut i = at + 1;
            while i < text.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            Some(i)
        }
        b'0'..=b'9' | b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-' => Some(at + 2),
        _ => None,
    }
}

/// The end of the word starting at `at`: whitespace and, on a command
/// line, shell metacharacters end it; quotes and substitutions inside
/// it are kept whole.
fn word_end(text: &str, at: usize, command_line: bool) -> usize {
    let bytes = text.as_bytes();
    let mut i = at;
    while i < text.len() {
        match bytes[i] {
            b' ' | b'\t' => break,
            b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' if command_line => break,
            b'\'' | b'"' => i = quoted_end(text, i),
            b'$' => match variable_end(text, i) {
                Some(end) => i = end,
                None => i += 1,
            },
            b'\\' if command_line => i = (i + 2).min(text.len()),
            _ => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color_of(line: &str, part: &str) -> Option<HighlightColor> {
        let start = line.find(part).unwrap();
        let end = start + part.len();
        semantic_spans(line)
            .into_iter()
            .find(|(range, _)| range.start <= start && end <= range.end)
            .map(|(_, color)| color)
    }

    #[test]
    fn the_long_server_command_colors_by_token() {
        let line = "root@OWRT:~# killall nndesk-server; sleep 1; nndesk-server \
            --data-dir /etc/nndesk/data --bind 0.0.0.0:21116 \
            --public-relay-url http://example.goip.de:21116 \
            --registration-mode open --access-key fake-key";
        assert_eq!(color_of(line, "root@OWRT:~#"), Some(PROMPT));
        assert_eq!(color_of(line, "killall"), Some(COMMAND));
        // The command after each `;` is a command again.
        assert_eq!(color_of(line, "sleep"), Some(COMMAND));
        assert_eq!(color_of(line, "1"), Some(NUMBER));
        assert_eq!(color_of(line, "--data-dir"), Some(OPTION));
        assert_eq!(color_of(line, "/etc/nndesk/data"), Some(PATH));
        assert_eq!(color_of(line, "0.0.0.0:21116"), Some(ADDRESS));
        assert_eq!(
            color_of(line, "http://example.goip.de:21116"),
            Some(ADDRESS)
        );
        assert_eq!(color_of(line, "open"), Some(VALUE));
        // A plain argument keeps the foreground.
        assert_eq!(color_of(line, "fake-key"), None);
    }

    #[test]
    fn prompt_variants_are_recognized() {
        for line in [
            "lian@web-01:~/app$ ls -la",
            "[root@web-01 ~]# systemctl restart nginx",
            "lian@macbook ~ % git status",
            "PS C:\\Users\\lian> Get-ChildItem",
            "C:\\Users\\lian> dir",
        ] {
            let spans = semantic_spans(line);
            assert_eq!(
                spans.first().map(|(_, color)| *color),
                Some(PROMPT),
                "{line}"
            );
        }
        assert_eq!(color_of("lian@web-01:~/app$ ls -la", "ls"), Some(COMMAND));
        assert_eq!(color_of("lian@web-01:~/app$ ls -la", "-la"), Some(OPTION));
    }

    #[test]
    fn separators_prefixes_and_assignments_keep_the_command() {
        let line = "root@h:~# FOO=bar sudo systemctl restart app && echo done | grep -i ok";
        assert_eq!(color_of(line, "FOO"), Some(NAME));
        assert_eq!(color_of(line, "sudo"), Some(KEYWORD));
        assert_eq!(color_of(line, "systemctl"), Some(COMMAND));
        assert_eq!(color_of(line, "echo"), Some(COMMAND));
        assert_eq!(color_of(line, "grep"), Some(COMMAND));
        assert_eq!(color_of(line, "&&"), Some(OPERATOR));
    }

    #[test]
    fn strings_variables_and_option_values() {
        let line = "root@h:~# echo \"hello $USER\" '$HOME' --config=/etc/app.conf --level=3";
        assert_eq!(color_of(line, "\"hello $USER\""), Some(STRING));
        assert_eq!(color_of(line, "'$HOME'"), Some(STRING));
        assert_eq!(color_of(line, "--config"), Some(OPTION));
        assert_eq!(color_of(line, "/etc/app.conf"), Some(PATH));
        assert_eq!(color_of(line, "3"), Some(NUMBER));
        let line = "root@h:~# cd ${HOME}/app && ls $(pwd)";
        assert_eq!(color_of(line, "${HOME}"), Some(VARIABLE));
        assert_eq!(color_of(line, "$(pwd)"), Some(VARIABLE));
    }

    #[test]
    fn output_lines_color_only_generic_tokens() {
        let line = "2026-12-22 08:58:02 INFO server listening on 0.0.0.0:21116 pid=1234";
        assert_eq!(color_of(line, "2026-12-22"), Some(DATETIME));
        assert_eq!(color_of(line, "08:58:02"), Some(DATETIME));
        assert_eq!(color_of(line, "0.0.0.0:21116"), Some(ADDRESS));
        assert_eq!(color_of(line, "pid"), Some(NAME));
        // Plain log words are not commands and keep the foreground.
        assert_eq!(color_of(line, "INFO"), None);
        assert_eq!(color_of(line, "listening"), None);
        // A log line is not mistaken for a prompt.
        let line = "user@example.com logged in at 09:12:03 from 10.0.0.8";
        assert_eq!(color_of(line, "user@example.com"), None);
        assert_eq!(color_of(line, "10.0.0.8"), Some(ADDRESS));
    }

    #[test]
    fn boundary_inputs_do_not_panic_and_stay_in_bounds() {
        // Empty, whitespace, control characters, unclosed quotes and
        // substitutions, a trailing escape, wide characters, and a
        // line far longer than any prompt: spans stay ordered, inside
        // the line, and on character boundaries.
        let long = format!("root@h:~# echo {}", "参数 ".repeat(4000));
        for line in [
            "",
            "   ",
            "\u{1b}[31mred\u{7} \u{0}bell",
            "root@h:~# echo \"never closed",
            "root@h:~# echo 'never closed",
            "root@h:~# echo ${UNCLOSED $(also",
            "root@h:~# echo trailing\\",
            "中文输出 没有提示符 192.168.1.1:22",
            long.as_str(),
        ] {
            let spans = semantic_spans(line);
            let mut previous = 0;
            for (range, _) in &spans {
                assert!(range.start >= previous, "{line:?}: {spans:?}");
                assert!(range.end <= line.len(), "{line:?}: {spans:?}");
                assert!(line.is_char_boundary(range.start));
                assert!(line.is_char_boundary(range.end));
                previous = range.end;
            }
        }
    }

    #[test]
    fn comments_and_redirections() {
        let line = "root@h:~# tail -f /var/log/app.log > /tmp/out.txt # follow";
        assert_eq!(color_of(line, "tail"), Some(COMMAND));
        assert_eq!(color_of(line, "/tmp/out.txt"), Some(PATH));
        assert_eq!(color_of(line, "# follow"), Some(COMMENT));
    }
}
