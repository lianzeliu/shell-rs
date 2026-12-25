//! The SCP fallback for a server without an SFTP subsystem, as a dropbear
//! router without `openssh-sftp-server` is: WinSCP manages such a host by
//! speaking SCP for the bytes and shell commands for everything else, and
//! so does this. It answers the same [`RemoteFs`] the SFTP client does, so
//! browsing, the editor and transfer batches run unchanged; a file being
//! written is gathered in a temporary file here and sent whole by SCP when
//! its handle closes, and one being read is fetched whole when it opens.
//!
//! The shell side is written for BusyBox `ash` and its applets (`ls`,
//! `date`, `mkdir`, `mv`, `rm`, `ln`, `chmod`, `chown`, `touch`), which is
//! what such a router has. Every path is single-quoted, so spaces, Chinese
//! and shell metacharacters in a name stay one argument. A name holding a
//! newline is the one shape the listing cannot carry, and one holding a
//! newline cannot be sent by the SCP protocol either; both fail plainly
//! rather than acting on some other file.

use super::{
    DirectoryEntry, DirectoryListing, EntryKind, FileMetadata, RemotePath, SftpChannelOpener,
    SftpError, client::RemoteFs,
};
use crate::{Charset, Latency, SshHandle};
use anyhow::{Result, anyhow, bail};
use russh_sftp::protocol::SftpHandle;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _},
    sync::{Semaphore, watch},
};

/// How long a shell command may take before it is given up on. A listing
/// of a large directory on a slow router forks `ls` and `date` per entry,
/// so this is generous; transfers have no such limit.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// How long SCP may take to answer its first handshake, which is how a
/// server without `scp` either is told apart from a slow one.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Exec channels at once. Each command or transfer holds one, and a
/// dropbear server allows only so many channels on a connection.
const MAX_CHANNELS: usize = 4;

/// A file being read or written: its bytes in a temporary file here until
/// the handle closes, when a written one goes to the server whole.
struct Handle {
    path: RemotePath,
    temporary: PathBuf,
    write: bool,
    /// Told when the upload this handle's close performs is done, so an
    /// `attributes` racing the close waits for the file to be there.
    done: Option<watch::Sender<bool>>,
}

pub(crate) struct ScpClient {
    opener: Arc<dyn SftpChannelOpener>,
    fingerprint: String,
    /// The login route's own connection, for measuring its round trip; a
    /// channel beside a terminal measures none, as SFTP there does not.
    ssh: Option<Arc<SshHandle>>,
    /// What the server's names are in, as for SFTP: shell output is
    /// decoded by it and paths are sent in it.
    charset: Charset,
    channels: Semaphore,
    handles: Mutex<HashMap<String, Handle>>,
    /// Uploads in flight by remote path, for `attributes` to wait on.
    pending: Mutex<HashMap<String, watch::Receiver<bool>>>,
    next_handle: AtomicU64,
}

impl ScpClient {
    pub fn new(
        opener: Arc<dyn SftpChannelOpener>,
        fingerprint: String,
        ssh: Option<Arc<SshHandle>>,
        charset: Charset,
    ) -> Self {
        Self {
            opener,
            fingerprint,
            ssh,
            charset,
            channels: Semaphore::new(MAX_CHANNELS),
            handles: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            next_handle: AtomicU64::new(0),
        }
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn charset(&self) -> Charset {
        self.charset
    }

    pub fn opener(&self) -> Arc<dyn SftpChannelOpener> {
        self.opener.clone()
    }

    pub async fn round_trip(&self) -> Option<Latency> {
        Some(crate::round_trip(self.ssh.as_deref()?).await)
    }

    /// Whether exec channels run at all on this connection, asked before
    /// the fallback is taken: a server that refuses both SFTP and exec
    /// should say so with the SFTP refusal, not connect and then fail
    /// every listing.
    pub async fn probe(&self) -> Result<()> {
        let (code, _) = self.shell("printf shellrs-scp").await?;
        if code == 0 {
            Ok(())
        } else {
            bail!("the server would not run a command")
        }
    }

    /// Run `command` in the server's shell and give back its exit code and
    /// everything it printed, standard error included: a failure's words
    /// are the server's own. The code rides a marker line, since a stream
    /// carries no exit status.
    async fn shell(&self, command: &str) -> Result<(i32, Vec<u8>)> {
        let _permit = self.channels.acquire().await.expect("semaphore open");
        let wrapped = format!("( {command} ) 2>&1; printf '\\n__SHELLRS_EXIT__%s\\n' \"$?\"");
        let channel = self.opener.open_exec(wrapped).await?;
        let mut stream = channel.stream;
        stream.shutdown().await.ok();
        let mut output = Vec::new();
        tokio::time::timeout(COMMAND_TIMEOUT, stream.read_to_end(&mut output))
            .await
            .map_err(|_| anyhow!("the command timed out"))??;
        let (body, code) = split_exit_marker(&output)
            .ok_or_else(|| anyhow!("the server ended the command without an answer"))?;
        Ok((code, body.to_vec()))
    }

    /// `shell`, failing with what the server printed when it failed.
    async fn shell_ok(&self, command: &str) -> Result<Vec<u8>> {
        let (code, output) = self.shell(command).await?;
        if code == 0 {
            Ok(output)
        } else {
            bail!(command_failure(&self.text_lossy(&output), code))
        }
    }

    /// `text` (a path, a link target) as one shell word in the host's
    /// encoding. The exec channel carries text, so bytes outside ASCII
    /// ride as `printf` octal escapes inside double quotes, which the
    /// shell neither splits nor globs; a character the encoding does not
    /// have is refused, as SFTP refuses it, not sent as some other name.
    fn word(&self, text: &str) -> Result<String> {
        let Some(bytes) = self.charset.encode(text) else {
            bail!(SftpError::NameNotInCharset {
                name: text
                    .split('/')
                    .find(|name| self.charset.encode(name).is_none())
                    .unwrap_or(text)
                    .into(),
            });
        };
        Ok(word_of(&bytes, self.charset == Charset::Utf8))
    }

    /// Server output as text for messages and fields that are ASCII
    /// whatever the encoding; names are decoded strictly where they are
    /// read, in `parse_listing` and `checked`.
    fn text_lossy(&self, bytes: &[u8]) -> String {
        match self.charset.encoding() {
            None => String::from_utf8_lossy(bytes).into_owned(),
            Some(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
        }
    }

    /// Output that must come back as the same name when sent again: a
    /// canonical path or a link target in some other encoding is refused,
    /// as SFTP refuses it.
    fn checked(&self, bytes: &[u8]) -> Result<String> {
        self.charset
            .decode(bytes)
            .filter(|text| !text.contains(char::REPLACEMENT_CHARACTER))
            .ok_or_else(|| anyhow!(SftpError::AmbiguousName))
    }

    pub async fn canonicalize(&self, path: &RemotePath) -> Result<RemotePath> {
        let command = format!(
            "p={}; if [ -d \"$p\" ]; then cd \"$p\" 2>/dev/null && pwd -P; \
             elif [ -e \"$p\" ] || [ -L \"$p\" ]; then \
             d=$(dirname \"$p\"); b=$(basename \"$p\"); \
             cd \"$d\" 2>/dev/null && printf '%s/%s\\n' \"$(pwd -P)\" \"$b\"; \
             else exit 3; fi",
            self.word(path.as_str())?
        );
        let output = self.shell_ok(&command).await?;
        let output = self.checked(trim_newline(&output))?;
        let resolved = output.as_str();
        // A file in the root came back as `//name`.
        let resolved = if let Some(rest) = resolved.strip_prefix("//") {
            format!("/{rest}")
        } else {
            resolved.to_string()
        };
        RemotePath::new(resolved)
    }

    /// A directory for the browser, as the SFTP client's `list` has it:
    /// canonical path, and what each link points to.
    pub async fn list(&self, path: &RemotePath) -> Result<DirectoryListing> {
        let path = self.canonicalize(path).await?;
        let mut entries = self.read_dir(&path).await?;
        for entry in &mut entries {
            if entry.metadata().kind() == EntryKind::Symlink
                && let Ok(child) = path.join(entry.name())
            {
                let target = self.stat(&child).await.ok().flatten();
                *entry = entry.clone().with_target_kind(target.map(|m| m.kind()));
            }
        }
        Ok(DirectoryListing::new(path.as_str(), entries))
    }

    /// One path's metadata as `ls -ldn` and `date -r` tell it, following
    /// links when `follow` is set; `None` when it is not there.
    async fn describe(&self, path: &RemotePath, follow: bool) -> Result<Option<FileMetadata>> {
        let (test, ls) = if follow {
            ("[ -e \"$p\" ]", "ls -Ldn")
        } else {
            ("[ -e \"$p\" ] || [ -L \"$p\" ]", "ls -ldn")
        };
        let command = format!(
            "p={}; if {test}; then {ls} \"$p\"; date -r \"$p\" +%s 2>/dev/null || echo 0; \
             else echo __SHELLRS_NOTFOUND__; fi",
            self.word(path.as_str())?
        );
        let output = self.shell_ok(&command).await?;
        let output = self.text_lossy(&output);
        if output.trim() == "__SHELLRS_NOTFOUND__" {
            return Ok(None);
        }
        let mut lines = output.lines();
        let line = lines.next().unwrap_or_default();
        let modified = lines.next().and_then(|at| at.trim().parse::<u32>().ok());
        Ok(Some(
            parse_ls_line(line, modified)
                .map(|(metadata, _, _)| metadata)
                .ok_or_else(|| anyhow!("could not read what the server said about {path}"))?,
        ))
    }

    /// Fetch `path` whole into `temporary` by the SCP source protocol.
    async fn download(&self, path: &RemotePath, temporary: &PathBuf) -> Result<()> {
        let _permit = self.channels.acquire().await.expect("semaphore open");
        let channel = self
            .opener
            .open_exec(format!("scp -f {}", self.word(path.as_str())?))
            .await?;
        let (mut reader, mut writer) = tokio::io::split(channel.stream);
        writer.write_all(&[0]).await?;
        let mut file = tokio::fs::File::create(temporary).await?;
        // Headers until the file's own: `T` times, then `C` with its size.
        let size = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                let line = read_scp_line(&mut reader).await?;
                match line.as_bytes().first() {
                    Some(b'T') => writer.write_all(&[0]).await?,
                    Some(b'C') => {
                        let size = line
                            .split_whitespace()
                            .nth(2)
                            .and_then(|size| size.parse::<u64>().ok())
                            .ok_or_else(|| anyhow!("the server sent a bad SCP header"))?;
                        writer.write_all(&[0]).await?;
                        break Ok::<_, anyhow::Error>(size);
                    }
                    Some(b'D') => bail!("{path} is a directory"),
                    _ => bail!(scp_refusal(&line)),
                }
            }
        })
        .await
        .map_err(|_| anyhow!("SCP didn't start in time"))??;
        let mut left = size;
        let mut buffer = vec![0u8; 64 * 1024];
        while left > 0 {
            let want = buffer.len().min(left as usize);
            let read = reader.read(&mut buffer[..want]).await?;
            if read == 0 {
                bail!("the connection ended during the download");
            }
            file.write_all(&buffer[..read]).await?;
            left -= read as u64;
        }
        file.flush().await?;
        drop(file);
        // The trailing zero byte, answered so the server ends cleanly.
        let mut end = [0u8; 1];
        if reader.read_exact(&mut end).await.is_ok() && end[0] != 0 {
            let message = read_scp_line(&mut reader).await.unwrap_or_default();
            bail!(scp_refusal(&format!("{}{message}", end[0] as char)));
        }
        writer.write_all(&[0]).await.ok();
        writer.shutdown().await.ok();
        Ok(())
    }

    /// Send `temporary` whole to `path` by the SCP sink protocol, keeping
    /// the mode of the file already there when there is one.
    async fn upload(&self, temporary: &PathBuf, path: &RemotePath) -> Result<()> {
        let name = path.file_name();
        if name.contains('\n') {
            bail!(SftpError::FileNameInvalid { name: name.into() });
        }
        let mode = self
            .metadata(path)
            .await
            .ok()
            .flatten()
            .and_then(|metadata| metadata.permissions())
            .map(|mode| mode & 0o777)
            .unwrap_or(0o644);
        let size = tokio::fs::metadata(temporary).await?.len();
        let _permit = self.channels.acquire().await.expect("semaphore open");
        let channel = self
            .opener
            .open_exec(format!("scp -t {}", self.word(path.parent().as_str())?))
            .await?;
        let (mut reader, mut writer) = tokio::io::split(channel.stream);
        tokio::time::timeout(HANDSHAKE_TIMEOUT, read_scp_ack(&mut reader))
            .await
            .map_err(|_| anyhow!("SCP didn't start in time"))??;
        let Some(name) = self.charset.encode(name) else {
            bail!(SftpError::NameNotInCharset { name: name.into() });
        };
        let mut header = format!("C{mode:04o} {size} ").into_bytes();
        header.extend_from_slice(&name);
        header.push(b'\n');
        writer.write_all(&header).await?;
        read_scp_ack(&mut reader).await?;
        let mut file = tokio::fs::File::open(temporary).await?;
        tokio::io::copy(&mut file, &mut writer).await?;
        writer.write_all(&[0]).await?;
        writer.flush().await?;
        read_scp_ack(&mut reader).await?;
        writer.shutdown().await.ok();
        Ok(())
    }

    /// A fresh handle over a new temporary file, registered as `path`'s
    /// pending upload when it is for writing.
    fn register(&self, path: RemotePath, temporary: PathBuf, write: bool) -> SftpHandle {
        let id = self.next_handle.fetch_add(1, Ordering::Relaxed);
        let handle = format!("scp-{id}");
        let done = write.then(|| {
            let (sender, receiver) = watch::channel(false);
            self.pending
                .lock()
                .expect("pending lock")
                .insert(path.to_string(), receiver);
            sender
        });
        self.handles.lock().expect("handles lock").insert(
            handle.clone(),
            Handle {
                path,
                temporary,
                write,
                done,
            },
        );
        handle.as_str().into()
    }

    fn temporary(&self) -> PathBuf {
        let id = self.next_handle.load(Ordering::Relaxed);
        std::env::temp_dir().join(format!("shellrs-scp-{}-{id}.tmp", std::process::id()))
    }

    /// The path a write should land on: a link's target, as writing over
    /// a link through SFTP writes what it points to, not the link.
    async fn write_target(&self, path: &RemotePath) -> Result<RemotePath> {
        if self
            .metadata(path)
            .await?
            .is_some_and(|metadata| metadata.kind() == EntryKind::Symlink)
            && let Ok(target) = self.readlink(path).await
        {
            if target.starts_with('/') {
                return RemotePath::new(target);
            }
            let parent = path.parent();
            let joined = format!("{}/{target}", parent.as_str().trim_end_matches('/'));
            return self.canonicalize(&RemotePath::new(joined)?).await;
        }
        Ok(path.clone())
    }
}

impl RemoteFs for ScpClient {
    async fn metadata(&self, path: &RemotePath) -> Result<Option<FileMetadata>> {
        self.describe(path, false).await
    }
    async fn stat(&self, path: &RemotePath) -> Result<Option<FileMetadata>> {
        self.describe(path, true).await
    }
    async fn read_dir(&self, path: &RemotePath) -> Result<Vec<DirectoryEntry>> {
        let command = format!(
            "cd {} 2>/dev/null || exit 3; \
             for name in * .[!.]* ..?*; do \
             [ -e \"$name\" ] || [ -L \"$name\" ] || continue; \
             set -- $(ls -ldn \"./$name\" 2>/dev/null); \
             [ $# -ge 5 ] || continue; \
             mtime=$(date -r \"./$name\" +%s 2>/dev/null || echo 0); \
             printf '%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$1\" \"$3\" \"$4\" \"$5\" \"$mtime\" \"$name\"; \
             done",
            self.word(path.as_str())?
        );
        let (code, output) = self.shell(&command).await?;
        if code != 0 {
            bail!(command_failure(&self.text_lossy(&output), code));
        }
        parse_listing(&output, self.charset)
    }
    async fn open(&self, path: &RemotePath, create: bool) -> Result<SftpHandle> {
        let temporary = self.temporary();
        if create {
            if self.metadata(path).await?.is_some() {
                bail!(SftpError::Exists {
                    name: path.file_name().into()
                });
            }
            tokio::fs::File::create(&temporary).await?;
            Ok(self.register(path.clone(), temporary, true))
        } else {
            // Written over at offsets, as a resumed upload does: start
            // from what is there, so the parts not rewritten stay.
            let target = self.write_target(path).await?;
            match self.metadata(&target).await? {
                Some(metadata) if metadata.kind() == EntryKind::File => {}
                Some(_) => bail!("{path} is not a file"),
                None => bail!("{path} does not exist"),
            }
            self.download(&target, &temporary).await?;
            Ok(self.register(target, temporary, true))
        }
    }
    async fn open_replace(&self, path: &RemotePath) -> Result<SftpHandle> {
        let target = self.write_target(path).await?;
        let temporary = self.temporary();
        tokio::fs::File::create(&temporary).await?;
        Ok(self.register(target, temporary, true))
    }
    async fn open_read(&self, path: &RemotePath) -> Result<SftpHandle> {
        let temporary = self.temporary();
        self.download(path, &temporary).await?;
        Ok(self.register(path.clone(), temporary, false))
    }
    async fn read(&self, handle: &SftpHandle, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        let temporary = self
            .handles
            .lock()
            .expect("handles lock")
            .get(handle_key(handle))
            .map(|handle| handle.temporary.clone())
            .ok_or_else(|| anyhow!("the file is not open"))?;
        let mut file = tokio::fs::File::open(&temporary).await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        let mut bytes = vec![0u8; len as usize];
        let mut read = 0;
        while read < bytes.len() {
            match file.read(&mut bytes[read..]).await? {
                0 => break,
                count => read += count,
            }
        }
        if read == 0 {
            Ok(None)
        } else {
            bytes.truncate(read);
            Ok(Some(bytes))
        }
    }
    async fn write(&self, handle: &SftpHandle, offset: u64, bytes: Vec<u8>) -> Result<()> {
        let temporary = self
            .handles
            .lock()
            .expect("handles lock")
            .get(handle_key(handle))
            .map(|handle| handle.temporary.clone())
            .ok_or_else(|| anyhow!("the file is not open"))?;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&temporary)
            .await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        file.write_all(&bytes).await?;
        file.flush().await?;
        Ok(())
    }
    async fn close(&self, handle: &SftpHandle) -> Result<()> {
        let Some(handle) = self
            .handles
            .lock()
            .expect("handles lock")
            .remove(handle_key(handle))
        else {
            return Ok(());
        };
        let result = if handle.write {
            self.upload(&handle.temporary, &handle.path).await
        } else {
            Ok(())
        };
        let _ = tokio::fs::remove_file(&handle.temporary).await;
        if let Some(done) = &handle.done {
            done.send_replace(true);
            self.pending
                .lock()
                .expect("pending lock")
                .remove(&handle.path.to_string());
        }
        result
    }
    async fn attributes(
        &self,
        path: &RemotePath,
        modified: Option<u32>,
        permissions: Option<u32>,
    ) -> Result<()> {
        // An upload of this path may still be landing (the close that
        // sends it races this call): wait for the file to be there.
        let pending = self
            .pending
            .lock()
            .expect("pending lock")
            .get(path.as_str())
            .cloned();
        if let Some(mut pending) = pending {
            let _ = tokio::time::timeout(Duration::from_secs(1800), pending.wait_for(|done| *done))
                .await;
        }
        let mut commands = Vec::new();
        if let Some(permissions) = permissions {
            commands.push(format!(
                "chmod {:o} {}",
                permissions & 0o7777,
                self.word(path.as_str())?
            ));
        }
        if let Some(modified) = modified {
            commands.push(format!(
                "touch -d @{} {} 2>/dev/null || touch -t {} {}",
                modified,
                self.word(path.as_str())?,
                touch_time(modified),
                self.word(path.as_str())?
            ));
        }
        if commands.is_empty() {
            return Ok(());
        }
        self.shell_ok(&commands.join("; ")).await.map(|_| ())
    }
    async fn mkdir(&self, path: &RemotePath) -> Result<()> {
        self.shell_ok(&format!("mkdir {}", self.word(path.as_str())?))
            .await
            .map(|_| ())
    }
    async fn symlink(&self, target: &str, path: &RemotePath) -> Result<()> {
        self.shell_ok(&format!(
            "ln -s {} {}",
            self.word(target)?,
            self.word(path.as_str())?
        ))
        .await
        .map(|_| ())
    }
    async fn readlink(&self, path: &RemotePath) -> Result<String> {
        let output = self
            .shell_ok(&format!("readlink {}", self.word(path.as_str())?))
            .await?;
        let target = self.checked(trim_newline(&output))?;
        if target.is_empty() {
            bail!(SftpError::NoLinkTarget);
        }
        Ok(target)
    }
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<()> {
        self.shell_ok(&format!(
            "mv {} {}",
            self.word(from.as_str())?,
            self.word(to.as_str())?
        ))
        .await
        .map(|_| ())
    }
    async fn remove(&self, path: &RemotePath) -> Result<()> {
        self.shell_ok(&format!("rm -f {}", self.word(path.as_str())?))
            .await
            .map(|_| ())
    }
    async fn rmdir(&self, path: &RemotePath) -> Result<()> {
        self.shell_ok(&format!("rmdir {}", self.word(path.as_str())?))
            .await
            .map(|_| ())
    }
    async fn set_properties(
        &self,
        path: &RemotePath,
        permissions: Option<u32>,
        ids: Option<(u32, u32)>,
    ) -> Result<()> {
        let mut commands = Vec::new();
        if let Some(permissions) = permissions {
            commands.push(format!(
                "chmod {:o} {}",
                permissions & 0o7777,
                self.word(path.as_str())?
            ));
        }
        if let Some((uid, gid)) = ids {
            commands.push(format!("chown {uid}:{gid} {}", self.word(path.as_str())?));
        }
        if commands.is_empty() {
            return Ok(());
        }
        self.shell_ok(&commands.join("; ")).await.map(|_| ())
    }
    async fn ids(&self, path: &RemotePath) -> Result<Option<(u32, u32)>> {
        let command = format!(
            "p={}; if [ -e \"$p\" ] || [ -L \"$p\" ]; then ls -ldn \"$p\"; \
             else echo __SHELLRS_NOTFOUND__; fi",
            self.word(path.as_str())?
        );
        let output = self.shell_ok(&command).await?;
        let output = self.text_lossy(&output);
        if output.trim() == "__SHELLRS_NOTFOUND__" {
            return Ok(None);
        }
        let line = output.lines().next().unwrap_or_default();
        Ok(parse_ls_line(line, None).and_then(|(_, uid, gid)| uid.zip(gid)))
    }
}

/// One argument for the server's shell: single-quoted, a quote in it
/// closed, escaped and reopened, so nothing in a name is shell syntax.
pub(crate) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `bytes`, a name in the host's encoding, as one shell word. ASCII runs
/// are single-quoted; a run of other bytes rides as `printf` octal
/// escapes in double quotes, where the shell does not split or glob what
/// comes back. UTF-8 text goes as it is, the exec channel carrying it.
pub(crate) fn word_of(bytes: &[u8], utf8: bool) -> String {
    if utf8 {
        return quote(std::str::from_utf8(bytes).unwrap_or_default());
    }
    let mut word = String::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] < 0x80 {
            let end = bytes[at..]
                .iter()
                .position(|byte| *byte >= 0x80)
                .map_or(bytes.len(), |offset| at + offset);
            word.push_str(&quote(
                std::str::from_utf8(&bytes[at..end]).unwrap_or_default(),
            ));
            at = end;
        } else {
            let end = bytes[at..]
                .iter()
                .position(|byte| *byte < 0x80)
                .map_or(bytes.len(), |offset| at + offset);
            word.push_str("\"$(printf '");
            for byte in &bytes[at..end] {
                word.push_str(&format!("\\{byte:03o}"));
            }
            word.push_str("')\"");
            at = end;
        }
    }
    if word.is_empty() {
        word.push_str("''");
    }
    word
}

/// The map key a handle this client handed out stands for.
fn handle_key(handle: &SftpHandle) -> &str {
    std::str::from_utf8(handle.as_bytes()).unwrap_or_default()
}

/// `output` without the newline a command ends its answer with.
fn trim_newline(output: &[u8]) -> &[u8] {
    let mut end = output.len();
    while end > 0 && matches!(output[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &output[..end]
}

/// Split the exit marker the shell wrapper appends off `output`.
pub(crate) fn split_exit_marker(output: &[u8]) -> Option<(&[u8], i32)> {
    let marker = b"\n__SHELLRS_EXIT__";
    let at = output
        .windows(marker.len())
        .rposition(|window| window == marker)?;
    let code = std::str::from_utf8(&output[at + marker.len()..])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some((&output[..at], code))
}

/// What a failed command is told as: its own words when it printed any.
fn command_failure(output: &str, code: i32) -> String {
    let words = output.trim();
    if words.is_empty() {
        format!("the command failed (exit {code})")
    } else {
        words.lines().last().unwrap_or(words).to_string()
    }
}

/// The listing script's lines: mode, uid, gid, size and mtime tabbed
/// before the name, which keeps whatever tabs and spaces it holds.
fn parse_listing(output: &[u8], charset: Charset) -> Result<Vec<DirectoryEntry>> {
    let mut entries = Vec::new();
    for line in output.split(|byte| *byte == b'\n') {
        let line = trim_newline(line);
        if line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(6, |byte| *byte == b'\t');
        let (Some(mode), Some(uid), Some(gid), Some(size), Some(modified), Some(name)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            bail!("could not read the server's listing");
        };
        if name.contains(&b'/') || name.contains(&0) || matches!(name, b"." | b"..") {
            bail!(SftpError::FileNameInvalid {
                name: charset.decode_lossy(name)
            });
        }
        // A name not in the host's encoding is listed to be seen, with
        // U+FFFD in it; every path made from it is refused, as in SFTP.
        let name = match charset.decode(name) {
            Some(name) if !name.contains(char::REPLACEMENT_CHARACTER) => name,
            _ => charset.decode_lossy(name),
        };
        let mode = std::str::from_utf8(mode).unwrap_or_default();
        let uid = std::str::from_utf8(uid).unwrap_or_default();
        let gid = std::str::from_utf8(gid).unwrap_or_default();
        let metadata = FileMetadata::new(
            kind_of(mode),
            std::str::from_utf8(size)
                .ok()
                .and_then(|size| size.parse().ok())
                .unwrap_or(0),
            std::str::from_utf8(modified)
                .ok()
                .and_then(|at| at.parse::<u32>().ok())
                .filter(|at| *at > 0),
            Some(mode_bits(mode)),
        );
        entries.push(
            DirectoryEntry::new(&name, metadata)
                .with_owner(Some(uid.to_string()), Some(gid.to_string()))
                .with_ids(uid.parse().ok().zip(gid.parse().ok())),
        );
    }
    Ok(entries)
}

/// An `ls -ldn` line's metadata and numeric owner and group:
/// `drwxr-xr-x 2 0 0 4096 Jan 1 12:00 name`, the name never read.
fn parse_ls_line(
    line: &str,
    modified: Option<u32>,
) -> Option<(FileMetadata, Option<u32>, Option<u32>)> {
    let mut fields = line.split_whitespace();
    let mode = fields.next()?;
    if mode.len() < 10 || !"-dlcbpsD".contains(mode.chars().next()?) {
        return None;
    }
    fields.next()?; // links
    let uid = fields.next()?.parse().ok();
    let gid = fields.next()?.parse().ok();
    let size = fields.next()?.parse().unwrap_or(0);
    Some((
        FileMetadata::new(
            kind_of(mode),
            size,
            modified.filter(|at| *at > 0),
            Some(mode_bits(mode)),
        ),
        uid,
        gid,
    ))
}

fn kind_of(mode: &str) -> EntryKind {
    match mode.chars().next() {
        Some('d') => EntryKind::Directory,
        Some('l') => EntryKind::Symlink,
        Some('-') => EntryKind::File,
        _ => EntryKind::Other,
    }
}

/// The permission and type bits an `ls` mode string stands for, as SFTP
/// reports them: `drwxr-sr-t` is `0o042755` with the sticky bit, and so on.
fn mode_bits(mode: &str) -> u32 {
    let type_bits = match mode.chars().next() {
        Some('d') => 0o040_000,
        Some('l') => 0o120_000,
        Some('-') => 0o100_000,
        Some('c') => 0o020_000,
        Some('b') => 0o060_000,
        Some('p') => 0o010_000,
        Some('s') => 0o140_000,
        _ => 0,
    };
    let mut bits = type_bits;
    for (at, letter) in mode.chars().skip(1).take(9).enumerate() {
        let shift = 8 - at as u32;
        match letter {
            'r' | 'w' | 'x' => bits |= 1 << shift,
            's' => bits |= (1 << shift) | if at < 3 { 0o4000 } else { 0o2000 },
            'S' => bits |= if at < 3 { 0o4000 } else { 0o2000 },
            't' => bits |= (1 << shift) | 0o1000,
            'T' => bits |= 0o1000,
            _ => {}
        }
    }
    bits
}

/// `epoch` as `touch -t` wants it, in UTC: the fallback for a `touch`
/// without `-d @…`, whose clock may then be the server's zone out.
fn touch_time(epoch: u32) -> String {
    let days = i64::from(epoch) / 86_400;
    let seconds = i64::from(epoch) % 86_400;
    // Civil from days (Howard Hinnant's algorithm), for the date part.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}.{:02}",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

/// One SCP header line, without its newline. A refusal byte starts one
/// too, and is kept for [`scp_refusal`] to word.
async fn read_scp_line(
    reader: &mut tokio::io::ReadHalf<Box<dyn crate::ChannelStream>>,
) -> Result<String> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        if reader.read_exact(&mut byte).await.is_err() {
            bail!("the connection ended during the transfer");
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 8192 {
            bail!("the server sent a bad SCP header");
        }
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

/// SCP's answer to a step: a zero byte, or a refusal with its words.
async fn read_scp_ack(
    reader: &mut tokio::io::ReadHalf<Box<dyn crate::ChannelStream>>,
) -> Result<()> {
    let mut byte = [0u8; 1];
    reader
        .read_exact(&mut byte)
        .await
        .map_err(|_| anyhow!("the connection ended during the transfer"))?;
    match byte[0] {
        0 => Ok(()),
        mark => {
            let message = read_scp_line(reader).await.unwrap_or_default();
            bail!(scp_refusal(&format!("{}{message}", mark as char)))
        }
    }
}

/// An SCP refusal line as a failure: the server's words after its mark.
fn scp_refusal(line: &str) -> String {
    let words = line.trim_start_matches(['\u{1}', '\u{2}']).trim();
    if words.is_empty() {
        "the server refused the transfer".to_string()
    } else {
        words.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_keeps_a_name_one_argument() {
        assert_eq!(quote("/etc/config"), "'/etc/config'");
        assert_eq!(quote("/tmp/a b/中文.txt"), "'/tmp/a b/中文.txt'");
        assert_eq!(
            quote("/tmp/it's $(reboot).txt"),
            "'/tmp/it'\\''s $(reboot).txt'"
        );
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn a_busybox_listing_parses_with_spaces_and_chinese() {
        // As the listing script prints it on OpenWrt: mode, uid, gid,
        // size, mtime, then the name as it is.
        let output = "drwxr-xr-x\t0\t0\t4096\t1735689600\tconfig\n\
                      -rw-r--r--\t0\t0\t1234\t1735689601\tmy file.txt\n\
                      lrwxrwxrwx\t0\t0\t7\t1735689602\tlink\n\
                      -rwxr-xr-x\t1000\t1000\t99\t1735689603\t中文 脚本.sh\n\
                      drwxrwxrwt\t0\t0\t60\t1735689604\ttmp\n";
        let entries = parse_listing(output.as_bytes(), Charset::Utf8).unwrap();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].name(), "config");
        assert_eq!(entries[0].metadata().kind(), EntryKind::Directory);
        assert_eq!(entries[0].metadata().permissions(), Some(0o040_755));
        assert_eq!(entries[0].metadata().modified(), Some(1735689600));
        assert_eq!(entries[0].ids(), Some((0, 0)));
        assert_eq!(entries[1].name(), "my file.txt");
        assert_eq!(entries[1].metadata().size(), 1234);
        assert_eq!(entries[2].metadata().kind(), EntryKind::Symlink);
        assert_eq!(entries[3].name(), "中文 脚本.sh");
        assert_eq!(entries[3].metadata().permissions(), Some(0o100_755));
        assert_eq!(entries[4].metadata().permissions(), Some(0o041_777));
    }

    #[test]
    fn an_ls_line_parses_and_other_shapes_do_not() {
        let (metadata, uid, gid) =
            parse_ls_line("drwxr-xr-x    2 0 0 4096 Jan  1 12:00 config", Some(7)).unwrap();
        assert_eq!(metadata.kind(), EntryKind::Directory);
        assert_eq!(metadata.size(), 4096);
        assert_eq!(metadata.modified(), Some(7));
        assert_eq!((uid, gid), (Some(0), Some(0)));
        assert!(parse_ls_line("ls: /nope: No such file or directory", None).is_none());
        assert!(parse_ls_line("", None).is_none());
    }

    #[test]
    fn mode_strings_become_bits() {
        assert_eq!(mode_bits("-rw-r--r--"), 0o100_644);
        assert_eq!(mode_bits("drwxr-sr-x"), 0o042_755);
        assert_eq!(mode_bits("-rwsr-xr-x"), 0o104_755);
        assert_eq!(mode_bits("lrwxrwxrwx"), 0o120_777);
    }

    #[test]
    fn the_exit_marker_splits_off_the_last_one() {
        assert_eq!(
            split_exit_marker(b"hello\n__SHELLRS_EXIT__0\n"),
            Some((b"hello".as_slice(), 0))
        );
        assert_eq!(
            split_exit_marker(b"__SHELLRS_EXIT__9\n__SHELLRS_EXIT__3\n"),
            Some((b"__SHELLRS_EXIT__9".as_slice(), 3))
        );
        assert_eq!(split_exit_marker(b"no marker"), None);
    }

    #[test]
    fn a_gbk_name_rides_as_octal_escapes() {
        // 中文.txt in GBK, in a path with a space and a quote.
        let bytes = Charset::Gbk.encode("/tmp/a b/中文's.txt").unwrap();
        assert_eq!(
            word_of(&bytes, false),
            "'/tmp/a b/'\"$(printf '\\326\\320\\316\\304')\"''\\''s.txt'"
        );
        assert_eq!(word_of(b"/etc/config", false), "'/etc/config'");
        assert_eq!(word_of("中文".as_bytes(), true), "'中文'");
    }

    #[test]
    fn a_gbk_listing_decodes_and_a_foreign_name_is_view_only() {
        let mut output = b"-rw-r--r--\t0\t0\t5\t1735689600\t".to_vec();
        output.extend_from_slice(b"\xd6\xd0\xce\xc4.txt\n");
        output.extend_from_slice(b"-rw-r--r--\t0\t0\t5\t1735689600\t\xff\xfe.bin\n");
        let entries = parse_listing(&output, Charset::Gbk).unwrap();
        assert_eq!(entries[0].name(), "中文.txt");
        assert!(entries[1].name().contains(char::REPLACEMENT_CHARACTER));
        // The same bytes on a UTF-8 host are view-only too.
        let entries = parse_listing(&output, Charset::Utf8).unwrap();
        assert!(entries[0].name().contains(char::REPLACEMENT_CHARACTER));
    }

    #[test]
    fn touch_time_is_the_utc_stamp() {
        assert_eq!(touch_time(0), "197001010000.00");
        assert_eq!(touch_time(1_735_689_600), "202501010000.00");
        assert_eq!(touch_time(1_735_689_661), "202501010001.01");
    }
}
