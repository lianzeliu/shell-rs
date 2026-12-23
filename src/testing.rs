//! What the unit tests share: starting processes without upsetting the
//! tests that need a closed socket to stay closed.

use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static FORKS: Mutex<()> = Mutex::new(());

/// Hold while starting a process, or while making a socket that must refuse
/// connections once it is closed.
///
/// macOS makes a socket and marks it not to be handed to started programs
/// in two steps. A process another test starts in between, on its own
/// thread, gets a copy of the socket and keeps it open as long as it runs:
/// a listener the test has closed still takes connections. A process gets
/// its copies only as it starts, so holding this around starting one and
/// around making the socket keeps the two apart.
pub fn no_forks() -> MutexGuard<'static, ()> {
    FORKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Run `script` with this machine's `sh`, with `PATH` set to `path` when
/// given. Unix only, like the tests that run scripts for real.
#[cfg(unix)]
pub fn sh(script: &str, path: Option<&str>) -> std::process::Output {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let _forks = no_forks();
    command.output().expect("sh runs")
}

/// A program on a terminal of its own: what it prints comes in on `output`.
/// Unix only, like `sh`.
#[cfg(unix)]
pub struct Pty {
    pub output: std::sync::mpsc::Receiver<Vec<u8>>,
    writer: std::fs::File,
    child: std::process::Child,
}

#[cfg(unix)]
impl Pty {
    pub fn write(&mut self, bytes: &[u8]) {
        use std::io::Write as _;
        self.writer.write_all(bytes).expect("pty takes input");
        self.writer.flush().expect("pty takes input");
    }
}

#[cfg(unix)]
impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start `argv` on a new terminal of 120 × 40.
#[cfg(unix)]
pub fn pty(argv: &[&str]) -> Pty {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::process::CommandExt as _;

    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: both descriptors are written by `openpty` before they are
    // read; the size is read by it and outlives the call.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    };
    assert_eq!(opened, 0, "pty opens");
    // SAFETY: `openpty` handed both descriptors to us.
    let (master, slave) = unsafe {
        (
            std::fs::File::from_raw_fd(master),
            std::fs::File::from_raw_fd(slave),
        )
    };
    let mut command = Command::new(argv[0]);
    command
        .args(&argv[1..])
        .env("TERM", "xterm-256color")
        .stdin(slave.try_clone().expect("pty slave clones"))
        .stdout(slave.try_clone().expect("pty slave clones"))
        .stderr(slave.try_clone().expect("pty slave clones"));
    let slave_fd = slave.as_raw_fd();
    // SAFETY: between fork and exec only async-signal-safe calls run:
    // a new session, with the slave as its controlling terminal.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = {
        let _forks = no_forks();
        command.spawn().expect("program starts")
    };
    drop(slave);
    let mut reader = master.try_clone().expect("pty reads");
    let writer = master;
    let (sender, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        while let Ok(count) = std::io::Read::read(&mut reader, &mut buffer) {
            if count == 0 || sender.send(buffer[..count].to_vec()).is_err() {
                break;
            }
        }
    });
    Pty {
        output,
        writer,
        child,
    }
}

/// Whether this machine's `sh` reads `script` without a syntax error.
pub fn sh_accepts(script: &str) -> bool {
    let mut command = Command::new("sh");
    command.args(["-n", "-c", script]);
    let _forks = no_forks();
    command.status().expect("sh runs").success()
}
