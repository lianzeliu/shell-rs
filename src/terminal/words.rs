//! How a command's words are quoted: a program named in a setting (the
//! external editor, 打开方式), and paths typed into a terminal (dropped
//! files, 插入路径).

use std::path::PathBuf;

/// How the words of a command are quoted.
// Each platform uses only its own; the tests use both everywhere.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quoting {
    /// As a POSIX shell reads them: single quotes, double quotes, and
    /// backslashes that take the next character as it is.
    Posix,
    /// As Windows programs read their command line, near enough: double
    /// quotes only; a backslash is part of the path.
    Windows,
}

#[cfg(not(windows))]
const QUOTING: Quoting = Quoting::Posix;
#[cfg(windows)]
const QUOTING: Quoting = Quoting::Windows;

/// The words of `line`, split at blanks outside quotes. `None` when a
/// quote is left open.
fn split_command(line: &str, quoting: Quoting) -> Option<Vec<String>> {
    let posix = quoting == Quoting::Posix;
    let mut words = Vec::new();
    let mut word = String::new();
    // Whether a word has begun: `""` is a word, empty.
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        // Inside double quotes a backslash quotes only what
                        // would otherwise end or expand them.
                        '\\' if posix => match chars.next()? {
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => {
                                word.push('\\');
                                word.push(c);
                            }
                        },
                        c => word.push(c),
                    }
                }
            }
            '\'' if posix => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '\\' if posix => {
                in_word = true;
                // A backslash at the very end stands for itself.
                word.push(chars.next().unwrap_or('\\'));
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// The words of a command typed into a setting (a program and its
/// arguments), as this platform quotes them; `None` when a quote is left
/// open.
pub fn command_words(line: &str) -> Option<Vec<String>> {
    split_command(line, QUOTING)
}

/// `word` as the field writes it, so `split_command` reads it back as one
/// word: a file chosen with the system's picker. On Windows it is wrapped
/// in double quotes when it has blanks; a path cannot have a double quote.
pub fn quote_word(word: &str) -> String {
    quote_word_for(word, QUOTING)
}

/// What files dropped on a terminal type (issue #181), as Terminal.app,
/// iTerm2 and Windows Terminal do: their paths, each one word to the shell,
/// with a space after each. Claude Code reads an image's path pasted so as
/// the image.
pub fn dropped_paths(paths: &[PathBuf]) -> String {
    dropped_paths_for(paths, QUOTING)
}

fn dropped_paths_for(paths: &[PathBuf], quoting: Quoting) -> String {
    paths
        .iter()
        .map(|path| dropped_path(&path.to_string_lossy(), quoting) + " ")
        .collect()
}

/// What 插入路径 in the left sidebar's 文件 types (issue #198), as dropped
/// files type theirs: for the Unix shell on the host beside it.
pub fn typed_paths(paths: &[String]) -> String {
    paths
        .iter()
        .map(|path| dropped_path(path, Quoting::Posix) + " ")
        .collect()
}

/// `path` as one word. On Unix with a backslash before each character the
/// shell would read otherwise, as Terminal.app writes it; a line break
/// after one would join the lines, so a path with one is in single quotes.
/// On Windows in double quotes, unless it has only letters, digits and
/// `\/:._-`: cmd and PowerShell treat different characters specially, and
/// a path cannot have a double quote.
fn dropped_path(path: &str, quoting: Quoting) -> String {
    match quoting {
        Quoting::Posix if path.contains(['\n', '\r']) => quote_word_for(path, quoting),
        Quoting::Posix => {
            let mut escaped = String::with_capacity(path.len());
            for c in path.chars() {
                if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/._-+@%:,=".contains(c) {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            escaped
        }
        Quoting::Windows => {
            if path
                .chars()
                .all(|c| c.is_alphanumeric() || r"\/:._-".contains(c))
            {
                path.to_string()
            } else {
                format!("\"{path}\"")
            }
        }
    }
}

fn quote_word_for(word: &str, quoting: Quoting) -> String {
    match quoting {
        Quoting::Posix => {
            let plain = !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_alphanumeric() || "/._-+@%:,=~".contains(c));
            if plain {
                word.to_string()
            } else {
                format!("'{}'", word.replace('\'', r"'\''"))
            }
        }
        Quoting::Windows => {
            if word.is_empty() || word.chars().any(char::is_whitespace) {
                format!("\"{word}\"")
            } else {
                word.to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str, quoting: Quoting) -> Vec<String> {
        split_command(line, quoting).expect("quotes are closed")
    }

    #[test]
    fn posix_commands_split_as_a_shell_reads_them() {
        let posix = Quoting::Posix;
        assert_eq!(words("/bin/zsh", posix), ["/bin/zsh"]);
        assert_eq!(
            words("  /bin/bash   --login -i ", posix),
            ["/bin/bash", "--login", "-i"]
        );
        assert_eq!(
            words(r#"'/opt/My Shells/fish' -C "echo \"hi\" \$HOME \n""#, posix),
            ["/opt/My Shells/fish", "-C", r#"echo "hi" $HOME \n"#]
        );
        assert_eq!(words(r"/opt/My\ Shells/nu", posix), ["/opt/My Shells/nu"]);
        assert_eq!(words(r#"sh -c '' """#, posix), ["sh", "-c", "", ""]);
        assert_eq!(words(r"a'b'c\", posix), [r"abc\"]);
        assert!(words("", posix).is_empty());
        assert_eq!(split_command("sh -c 'exit", posix), None);
        assert_eq!(split_command(r#"sh -c "exit\""#, posix), None);
    }

    #[test]
    fn windows_commands_keep_their_backslashes() {
        let windows = Quoting::Windows;
        assert_eq!(
            words(
                r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#,
                windows
            ),
            [r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoLogo"]
        );
        assert_eq!(
            words(r"C:\Windows\System32\cmd.exe /k cd \d", windows),
            [r"C:\Windows\System32\cmd.exe", "/k", "cd", r"\d"]
        );
        // A single quote is no quote to Windows.
        assert_eq!(
            words("cmd /c echo 'a b'", windows),
            ["cmd", "/c", "echo", "'a", "b'"]
        );
        assert_eq!(split_command(r#""C:\Program Files"#, windows), None);
    }

    #[test]
    fn a_chosen_file_reads_back_as_one_word() {
        for (quoting, path) in [
            (Quoting::Posix, "/bin/zsh"),
            (
                Quoting::Posix,
                "/Applications/My Shell.app/Contents/MacOS/sh",
            ),
            (Quoting::Posix, "/opt/it's/fish"),
            (Quoting::Posix, "/opt/$HOME/\"x\"\\y"),
            (Quoting::Windows, r"C:\Windows\System32\cmd.exe"),
            (Quoting::Windows, r"C:\Program Files\PowerShell\7\pwsh.exe"),
        ] {
            let quoted = quote_word_for(path, quoting);
            assert_eq!(words(&quoted, quoting), [path], "{quoted}");
        }
        assert_eq!(quote_word_for("/bin/zsh", Quoting::Posix), "/bin/zsh");
        assert_eq!(
            quote_word_for(r"C:\Program Files\Git\bin\bash.exe", Quoting::Windows),
            r#""C:\Program Files\Git\bin\bash.exe""#
        );
    }

    #[test]
    fn dropped_files_type_their_paths_as_terminal_app_does() {
        let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            dropped_paths_for(
                &paths(&["/Users/me/截图 1.png", "/tmp/a(1)&b's.txt"]),
                Quoting::Posix
            ),
            r"/Users/me/截图\ 1.png /tmp/a\(1\)\&b\'s.txt "
        );
        assert_eq!(
            dropped_paths_for(
                &paths(&[r"C:\Users\me\报告.docx", r"C:\Users\me\My File.txt"]),
                Quoting::Windows
            ),
            r#"C:\Users\me\报告.docx "C:\Users\me\My File.txt" "#
        );
        for path in [
            "/plain/path-1_2.3+x@y%z:w,v=u",
            "/a b/$HOME/`id`/\"q\"/'s'/\\/!*?[]{}()<>|;&#~^\t",
            "/two\nlines",
        ] {
            let typed = dropped_path(path, Quoting::Posix);
            assert_eq!(words(&typed, Quoting::Posix), [path], "{typed}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sh_reads_dropped_paths_back_as_they_were() {
        let paths = [
            "/a b/$HOME/`id`/\"q\"/'s'/\\/!*?[]{}()<>|;&#~^\t%=,+@:",
            "/two\nlines",
            "/文件/截图 1.png",
        ];
        let typed = dropped_paths_for(
            &paths.iter().map(PathBuf::from).collect::<Vec<_>>(),
            Quoting::Posix,
        );
        let output = crate::testing::sh(&format!("printf '%s\\0' {typed}"), None);
        assert!(output.status.success());
        let read: Vec<_> = output
            .stdout
            .split(|&byte| byte == 0)
            .filter(|word| !word.is_empty())
            .map(|word| String::from_utf8(word.to_vec()).unwrap())
            .collect();
        assert_eq!(read, paths);
    }
}
