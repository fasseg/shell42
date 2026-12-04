//! `$XDG_RUNTIME_DIR/shell42.sock`: one line in, one reply out, per connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("shell42.sock")
}

/// Client side.
pub fn send(cmd: &str) -> std::io::Result<String> {
    let mut s = UnixStream::connect(socket_path())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(cmd.trim().as_bytes())?;
    s.write_all(b"\n")?;
    s.shutdown(std::net::Shutdown::Write)?;
    let mut out = String::new();
    s.read_to_string(&mut out)?;
    Ok(out.trim_end().to_owned())
}

/// A received command plus the channel its reply goes back on.
pub struct Request {
    pub cmd: String,
    pub reply: mpsc::Sender<String>,
}

/// Binds the socket and forwards each command to `forward`. Runs on its own thread.
pub fn serve(forward: impl Fn(Request) + Send + 'static) -> std::io::Result<()> {
    let path = socket_path();
    // Stale socket from a crashed run (liveness was checked by the caller).
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new().name("control".into()).spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&conn).take(4096).read_line(&mut line).is_err() {
                continue;
            }
            let (tx, rx) = mpsc::channel();
            forward(Request { cmd: line.trim().to_owned(), reply: tx });
            let reply = rx.recv_timeout(Duration::from_secs(4)).unwrap_or_else(|_| "error: timeout".into());
            let _ = conn.write_all(reply.as_bytes());
        }
    })?;
    Ok(())
}
