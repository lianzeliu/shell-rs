//! One ShellRS per data directory: a second launch hands the running one
//! the link it was opened with (if any) over a local socket and exits, so
//! the running window comes forward and opens it. This is the whole of
//! the channel; it takes no commands.

mod link;
#[cfg(windows)]
mod pipe_windows;

use std::{
    ffi::OsString,
    io::{self, BufReader},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub use link::{OpenLink, link_arguments};

/// The arguments ShellRS was opened with, without the program and without
/// macOS's process serial number; `None` for a plain double-click.
pub fn command_line_arguments() -> Option<Vec<OsString>> {
    let args: Vec<OsString> = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .collect();
    (!args.is_empty()).then_some(args)
}

/// What travels over the socket: one frame, a `J` byte, four bytes of
/// big-endian length, then JSON. The shape is the one ShellRS has always
/// sent itself, so a copy from before still understands a re-open.
const MAX_FRAME: u32 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Envelope {
    version: u32,
    request: Request,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    /// Bring the window forward, and open `open` in it. Without a link it
    /// is `{"type":"activate"}`, as it always was.
    Activate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        open: Option<OpenLink>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply {
    Activated,
    Error { code: String, message: String },
}

fn write_json(writer: &mut impl io::Write, message: &impl Serialize) -> io::Result<()> {
    let payload = serde_json::to_vec(message).map_err(io::Error::other)?;
    let length = u32::try_from(payload.len())
        .ok()
        .filter(|length| *length <= MAX_FRAME)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut header = [0; 5];
    header[0] = b'J';
    header[1..].copy_from_slice(&length.to_be_bytes());
    writer.write_all(&header)?;
    writer.write_all(&payload)?;
    writer.flush()
}

/// The next frame's payload, or `None` when the peer closed cleanly
/// between frames.
fn read_frame(reader: &mut impl io::Read) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0; 5];
    match reader.read_exact(&mut header[..1]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        result => result?,
    }
    if header[0] != b'J' {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unknown frame"));
    }
    reader.read_exact(&mut header[1..])?;
    let length = u32::from_be_bytes(header[1..].try_into().unwrap());
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0; length as usize];
    reader.read_exact(&mut payload)?;
    Ok(Some(payload))
}

/// Links a re-open handed over, oldest first, until the app takes them.
type Activation = Arc<Mutex<Option<Vec<OpenLink>>>>;

/// Listens for re-opens until dropped.
pub struct InstanceServer {
    activation: Activation,
    _listener: Listener,
}

impl InstanceServer {
    /// Take over `endpoint` (from [`crate::app::instance_socket_path`]),
    /// which must not be another running ShellRS's. Only the user running
    /// the app can connect.
    pub fn reserve(endpoint: PathBuf) -> io::Result<Self> {
        let activation: Activation = Arc::new(Mutex::new(None));
        let listener = listen(endpoint, activation.clone())?;
        Ok(Self {
            activation,
            _listener: listener,
        })
    }

    /// Whether ShellRS was opened again since this was last asked, and
    /// the links it was opened with, oldest first: `Some` and empty for a
    /// plain re-open. The request threads cannot reach the window, so the
    /// app asks here on a timer, then comes forward and opens them.
    pub fn take_activation(&self) -> Option<Vec<OpenLink>> {
        self.activation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }
}

/// Read one re-open request and answer it. Anything else is refused: this
/// channel carries no commands.
fn serve(
    reader: &mut impl io::Read,
    writer: &mut impl io::Write,
    activation: &Activation,
) -> io::Result<()> {
    let Some(payload) = read_frame(reader)? else {
        return Ok(());
    };
    let reply = match serde_json::from_slice::<Envelope>(&payload) {
        Ok(Envelope {
            request: Request::Activate { open },
            ..
        }) => {
            activation
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get_or_insert_with(Vec::new)
                .extend(open);
            Reply::Activated
        }
        Err(error) => Reply::Error {
            code: "bad_request".into(),
            message: error.to_string(),
        },
    };
    write_json(writer, &reply)
}

fn another_app() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrInUse,
        crate::i18n::t!("workspace.instance.another_app").to_string(),
    )
}

/// Who is on the other end of `stream`, by user id. The socket file is
/// the user's alone already; this is the check again, as the channel
/// always made it.
#[cfg(all(unix, target_os = "linux"))]
fn peer_uid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd as _;
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    (result == 0).then_some(credentials.uid)
}

#[cfg(all(unix, target_os = "macos"))]
fn peer_uid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd as _;
    let mut credentials: libc::xucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::xucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERCRED,
            (&mut credentials as *mut libc::xucred).cast(),
            &mut length,
        )
    };
    (result == 0).then_some(credentials.cr_uid)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn peer_uid(_stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    // No peer credentials to ask for; the socket's own permissions stand.
    Some(unsafe { libc::getuid() })
}

/// The listening thread, stopped when dropped. On Unix, the socket file
/// goes with it.
#[cfg(unix)]
struct Listener {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The socket is the user's alone, and every caller's user id is checked
/// again.
#[cfg(unix)]
fn listen(socket: PathBuf, activation: Activation) -> io::Result<Listener> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::os::unix::net::{UnixListener, UnixStream};

    if std::fs::symlink_metadata(&socket).is_ok() {
        if UnixStream::connect(&socket).is_ok() {
            return Err(another_app());
        }
        // Left behind by a ShellRS that did not get to clean up.
        std::fs::remove_file(&socket)?;
    }
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    let owner = std::fs::metadata(&socket)?.uid();
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("shellrs-instance".into())
        .spawn({
            let stop = stop.clone();
            move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if peer_uid(&stream) != Some(owner) {
                                continue;
                            }
                            let activation = activation.clone();
                            let _ = std::thread::Builder::new()
                                .name("shellrs-instance-request".into())
                                .spawn(move || {
                                    // A caller that hangs up mid-answer is
                                    // no one's problem.
                                    let _ = serve(
                                        &mut BufReader::new(&stream),
                                        &mut &stream,
                                        &activation,
                                    );
                                });
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(_) => break,
                    }
                }
            }
        })?;
    Ok(Listener {
        socket,
        stop,
        thread: Some(thread),
    })
}

/// The listening thread, stopped when dropped.
#[cfg(windows)]
struct Listener {
    pipe: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(windows)]
impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // The thread waits in ConnectNamedPipe; a caller wakes it. Until it
        // has gone: between two pipe instances there is nothing to connect
        // to, so one knock may not be heard.
        while !thread.is_finished() {
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.pipe);
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = thread.join();
    }
}

/// A named pipe only the current user can open, and only from this
/// machine. Its name is the machine's, not a file of the user's, so it is
/// created as the first instance: if anyone already holds it, the server
/// does not start.
#[cfg(windows)]
fn listen(pipe: PathBuf, activation: Activation) -> io::Result<Listener> {
    let first = pipe_windows::create_instance(&pipe, true).map_err(|error| {
        if pipe_windows::is_taken(&error) {
            another_app()
        } else {
            error
        }
    })?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("shellrs-instance".into())
        .spawn({
            let (pipe, stop) = (pipe.clone(), stop.clone());
            move || {
                let mut waiting = first;
                loop {
                    let connected = pipe_windows::wait_for_client(&waiting);
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    // The next instance first, so a caller arriving now
                    // finds the pipe busy rather than gone.
                    let next = loop {
                        match pipe_windows::create_instance(&pipe, false) {
                            Ok(next) => break Some(next),
                            Err(_) if !stop.load(Ordering::Acquire) => {
                                std::thread::sleep(Duration::from_millis(100))
                            }
                            Err(_) => break None,
                        }
                    };
                    let Some(next) = next else {
                        break;
                    };
                    let current = std::mem::replace(&mut waiting, next);
                    // Otherwise the caller came and went already.
                    if connected.is_ok() {
                        answer(std::fs::File::from(current), &activation);
                    }
                }
            }
        })?;
    Ok(Listener {
        pipe,
        stop,
        thread: Some(thread),
    })
}

/// Answer a connected caller on a thread of its own. Closing the pipe
/// afterwards keeps what the caller has not read yet: only
/// `DisconnectNamedPipe` would throw it away.
#[cfg(windows)]
fn answer(pipe: std::fs::File, activation: &Activation) {
    let activation = activation.clone();
    let _ = std::thread::Builder::new()
        .name("shellrs-instance-request".into())
        .spawn(move || {
            let _ = serve(&mut BufReader::new(&pipe), &mut &pipe, &activation);
        });
}

#[cfg(not(any(unix, windows)))]
struct Listener;

#[cfg(not(any(unix, windows)))]
fn listen(_: PathBuf, _: Activation) -> io::Result<Listener> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

/// How long a running app gets to say it heard that it should come
/// forward. One too busy to answer is running all the same.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(2);

/// Ask the ShellRS listening at `endpoint` to bring its window forward,
/// and to open `open` there; whether there is one. `false` means nothing
/// is running there and the caller is free to start.
///
/// Whatever takes the connection counts as running, whether or not it
/// understands the request: a second copy on the same data would be worse
/// than a window left behind.
pub fn activate_running_app(endpoint: &Path, open: Option<OpenLink>) -> bool {
    let Ok(stream) = connect(endpoint) else {
        return false;
    };
    // On a thread, because a pipe cannot be read with a timeout and an app
    // that hangs must not hang the one being opened.
    let (done, heard) = mpsc::channel();
    let asked = std::thread::Builder::new()
        .name("shellrs-activate".into())
        .spawn(move || {
            let _ = done.send(ask_to_come_forward(&stream, open));
        });
    if asked.is_ok() {
        let _ = heard.recv_timeout(ACTIVATION_TIMEOUT);
    }
    true
}

/// Send the request and wait for the answer, whatever it says: by then the
/// app has the request.
fn ask_to_come_forward<S>(stream: S, open: Option<OpenLink>) -> io::Result<()>
where
    S: Copy + io::Read + io::Write,
{
    let mut writer = stream;
    write_json(
        &mut writer,
        &Envelope {
            version: 2,
            request: Request::Activate { open },
        },
    )?;
    read_frame(&mut BufReader::new(stream)).map(|_| ())
}

#[cfg(unix)]
fn connect(socket: &Path) -> io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(socket)
}

/// Open the app's pipe, and make sure it is the app's before saying
/// anything: the name is the machine's, so someone else could hold it.
#[cfg(windows)]
fn connect(pipe: &Path) -> io::Result<std::fs::File> {
    let pipe = pipe_windows::open(pipe)?;
    if !pipe_windows::owned_by_current_user(&pipe)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "foreign pipe",
        ));
    }
    Ok(pipe)
}

#[cfg(not(any(unix, windows)))]
fn connect(_: &Path) -> io::Result<std::fs::File> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activating_without_a_link_is_what_it_always_was() {
        let plain = Envelope {
            version: 2,
            request: Request::Activate { open: None },
        };
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"version":2,"request":{"type":"activate"}}"#
        );
    }

    #[test]
    fn a_reopen_hands_its_link_over() {
        let activation: Activation = Arc::new(Mutex::new(None));
        let mut wire = Vec::new();
        write_json(
            &mut wire,
            &Envelope {
                version: 2,
                request: Request::Activate {
                    open: Some(OpenLink {
                        url: "ssh://token@10.0.0.9:2222".into(),
                        tab: Some("堡垒机".into()),
                        session: None,
                    }),
                },
            },
        )
        .unwrap();
        let mut answer = Vec::new();
        serve(&mut wire.as_slice(), &mut answer, &activation).unwrap();
        let links = activation.lock().unwrap().take().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "ssh://token@10.0.0.9:2222");
        assert_eq!(
            read_frame(&mut answer.as_slice()).unwrap().unwrap(),
            br#"{"type":"activated"}"#
        );
    }
}
