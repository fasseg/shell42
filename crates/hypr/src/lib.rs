//! Minimal Hyprland IPC for Hyprland >= 0.55 (Lua config).
//!
//! Requests go to `.socket.sock` (one connection per request); events stream from `.socket2.sock`.
//! Dispatchers are Lua expressions (`dispatch hl.dsp.focus({...})`), config changes are Lua
//! statements (`eval hl.monitor({...})`). `keyword` is rejected under Lua configs and is not offered.

mod event;
mod lua;
mod model;

pub use event::{Event, parse_event};
pub use lua::lua_str;
pub use model::{Client, Monitor, Workspace, WorkspaceRef};

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HYPRLAND_INSTANCE_SIGNATURE / XDG_RUNTIME_DIR not set")]
    NoInstance,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("hyprland: {0}")]
    Hyprland(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Location of one Hyprland instance's sockets.
#[derive(Debug, Clone)]
pub struct Hypr {
    dir: PathBuf,
}

impl Hypr {
    pub fn from_env() -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or(Error::NoInstance)?;
        let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").ok_or(Error::NoInstance)?;
        let mut dir = PathBuf::from(runtime);
        dir.push("hypr");
        dir.push(sig);
        Ok(Self { dir })
    }

    pub fn request_socket(&self) -> PathBuf {
        self.dir.join(".socket.sock")
    }

    pub fn event_socket(&self) -> PathBuf {
        self.dir.join(".socket2.sock")
    }

    /// Sends one raw request and returns the full reply.
    pub fn request(&self, cmd: &str) -> Result<String> {
        let mut s = UnixStream::connect(self.request_socket())?;
        s.write_all(cmd.as_bytes())?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        Ok(out)
    }

    /// `j/<what>` JSON query.
    pub fn query<T: serde::de::DeserializeOwned>(&self, what: &str) -> Result<T> {
        let reply = self.request(&format!("j/{what}"))?;
        Ok(serde_json::from_str(&reply)?)
    }

    /// Runs a Lua dispatcher expression, e.g. `hl.dsp.focus({ workspace = 3 })`.
    pub fn dispatch(&self, expr: &str) -> Result<()> {
        check(self.request(&format!("dispatch {expr}"))?)
    }

    /// Runs Lua statements (several allowed, `;`-separated), e.g. `hl.monitor({...})`.
    pub fn eval(&self, code: &str) -> Result<()> {
        check(self.request(&format!("eval {code}"))?)
    }

    /// Spawns a command through Hyprland so it inherits the compositor's environment.
    pub fn exec(&self, cmd: &str) -> Result<()> {
        self.dispatch(&format!("hl.dsp.exec_cmd({})", lua_str(cmd)))
    }

    pub fn monitors(&self) -> Result<Vec<Monitor>> {
        self.query("monitors all")
    }

    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        self.query("workspaces")
    }

    pub fn clients(&self) -> Result<Vec<Client>> {
        self.query("clients")
    }

    pub fn active_workspace(&self) -> Result<Workspace> {
        self.query("activeworkspace")
    }
}

fn check(reply: String) -> Result<()> {
    let r = reply.trim();
    if r == "ok" || r.is_empty() {
        Ok(())
    } else {
        Err(Error::Hyprland(r.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_ok_and_error() {
        assert!(check("ok".into()).is_ok());
        assert!(check("ok\n".into()).is_ok());
        let e = check("error: [string]:1: boom".into()).unwrap_err();
        assert!(e.to_string().contains("boom"));
    }
}
