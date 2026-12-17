//! Receives events from the hook helper over a Unix socket in
//! `~/.notch-island`, one JSON message per connection.
//!
//! Normally launchd owns the socket and starts the app when a hook first
//! connects, so nothing runs while no agent is working. Started by hand, the
//! app opens the socket itself.

use notch_island::paths;
use std::ffi::{c_char, c_int, c_void};
use std::io::{ErrorKind, Read};
use std::os::fd::FromRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

pub struct Listener {
    pub socket: UnixListener,
    /// True when launchd holds the socket. The app can then quit while idle:
    /// launchd keeps listening and starts it again for the next event.
    pub on_demand: bool,
}

pub enum ListenError {
    /// Another copy of the app already owns the socket.
    AlreadyRunning,
    Failed(std::io::Error),
}

pub fn listen() -> Result<Listener, ListenError> {
    let listener = match from_launchd() {
        Some(socket) => Listener { socket, on_demand: true },
        None => Listener { socket: bind()?, on_demand: false },
    };
    // Reading happens on the main thread, which must never wait on a socket
    // with nothing in it.
    listener.socket.set_nonblocking(true).map_err(ListenError::Failed)?;
    Ok(listener)
}

/// The socket named `Listeners` in the app's launchd job, if launchd started us.
fn from_launchd() -> Option<UnixListener> {
    extern "C" {
        fn launch_activate_socket(name: *const c_char, descriptors: *mut *mut c_int, count: *mut usize) -> c_int;
        fn free(pointer: *mut c_void);
    }
    unsafe {
        let mut descriptors: *mut c_int = std::ptr::null_mut();
        let mut count = 0;
        if launch_activate_socket(c"Listeners".as_ptr(), &mut descriptors, &mut count) != 0 {
            return None;
        }
        let first = (count > 0).then(|| *descriptors);
        free(descriptors.cast());
        first.map(|descriptor| UnixListener::from_raw_fd(descriptor))
    }
}

fn bind() -> Result<UnixListener, ListenError> {
    let path = paths::socket();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(paths::support_dir())
        .map_err(ListenError::Failed)?;

    if UnixStream::connect(&path).is_ok() {
        return Err(ListenError::AlreadyRunning);
    }
    // Whatever is there is left over from a copy that has gone.
    let _ = std::fs::remove_file(&path);
    let socket = UnixListener::bind(&path).map_err(ListenError::Failed)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(ListenError::Failed)?;
    Ok(socket)
}

/// Reads every message waiting on the socket, in the order they arrived.
pub fn receive(socket: &UnixListener, mut deliver: impl FnMut(Vec<u8>)) {
    loop {
        let stream = match socket.accept() {
            Ok((stream, _)) => stream,
            Err(error) if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::ConnectionAborted) => continue,
            Err(_) => return, // nothing more waiting
        };
        // The hook writes its message the moment it connects. The timeout is
        // only so that a client which stalls can't hold up the app.
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut message = Vec::new();
        let _ = stream.take(256 * 1024).read_to_end(&mut message);
        if !message.is_empty() {
            deliver(message);
        }
    }
}
