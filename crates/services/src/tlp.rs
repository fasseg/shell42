//! TLP power management. Profile, power source and manual mode come from `/run/tlp` (world
//! readable, polled); changes go through `pkexec tlp <cmd>`.

use crate::runtime::{Sink, Update};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

const RUN: &str = "/run/tlp";
const TLP: &str = "/usr/bin/tlp";
const POLL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Performance,
    Balanced,
    PowerSaver,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Performance, Self::Balanced, Self::PowerSaver];

    /// TLP's profile codes (`PP_PRF=0`, `PP_BAL=1`, `PP_SAV=2`).
    fn from_code(s: &str) -> Option<Self> {
        match s.trim() {
            "0" => Some(Self::Performance),
            "1" => Some(Self::Balanced),
            "2" => Some(Self::PowerSaver),
            _ => None,
        }
    }

    /// `tlp` subcommand, same names as power-profiles-daemon.
    pub fn arg(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::PowerSaver => "power-saver",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Balanced => "Balanced",
            Self::PowerSaver => "Power saver",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tlp {
    /// TLP is installed and has run (`last_pwr` exists).
    pub available: bool,
    pub profile: Option<Profile>,
    /// Power source at TLP's last run: `Some(true)` = AC.
    pub on_ac: Option<bool>,
    /// Profile pinned by `tlp ac`/`tlp bat`; `None` = switching by power source.
    pub manual: Option<Profile>,
}

/// From `last_pwr` (`"<profile> <source>"`) and `manual_mode` (`"<profile>"`).
pub fn parse(last_pwr: Option<&str>, manual: Option<&str>) -> Tlp {
    let Some(lp) = last_pwr else { return Tlp::default() };
    let mut it = lp.split_whitespace();
    let profile = it.next().and_then(Profile::from_code);
    let on_ac = match it.next() {
        Some("0") => Some(true),
        Some("1") => Some(false),
        _ => None,
    };
    Tlp { available: true, profile, on_ac, manual: manual.and_then(Profile::from_code) }
}

fn read() -> Tlp {
    if !std::path::Path::new(TLP).exists() {
        return Tlp::default();
    }
    let f = |name: &str| std::fs::read_to_string(format!("{RUN}/{name}")).ok();
    parse(f("last_pwr").as_deref(), f("manual_mode").as_deref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlpCmd {
    Profile(Profile),
    /// `tlp start`: back to the profile assigned to the power source.
    Auto,
    /// Pin the AC profile.
    Ac,
    /// Pin the battery profile.
    Bat,
    /// Charge to 100 % once.
    FullCharge,
    /// Re-apply the configured charge thresholds.
    SetCharge,
}

impl TlpCmd {
    pub fn arg(self) -> &'static str {
        match self {
            Self::Profile(p) => p.arg(),
            Self::Auto => "start",
            Self::Ac => "ac",
            Self::Bat => "bat",
            Self::FullCharge => "fullcharge",
            Self::SetCharge => "setcharge",
        }
    }
}

/// Runs `pkexec tlp <cmd>` (argv only, fixed subcommands). `Err` carries a user-facing reason;
/// a dismissed auth dialog is not an error.
pub(crate) async fn exec(cmd: TlpCmd) -> Result<(), String> {
    let o = tokio::process::Command::new("pkexec")
        .args([TLP, cmd.arg()])
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("pkexec: {e}"))?;
    let stderr = String::from_utf8_lossy(&o.stderr);
    let stderr = stderr.trim();
    if !o.status.success() {
        log::warn!("tlp {}: {} {stderr}", cmd.arg(), o.status);
    }
    failure(o.status.code(), stderr).map_or(Ok(()), Err)
}

/// Maps pkexec's exit code (126 = dismissed, 127 = not authorised / no agent) to a message.
fn failure(code: Option<i32>, stderr: &str) -> Option<String> {
    match code {
        Some(0 | 126) => None,
        Some(127) if stderr.contains("authentication agent") => {
            Some("No polkit authentication agent is running (e.g. hyprpolkitagent).".into())
        }
        Some(127) => Some("Not authorised by polkit.".into()),
        _ if stderr.is_empty() => Some(format!("tlp exited with {code:?}.")),
        _ => Some(stderr.lines().last().unwrap_or(stderr).to_owned()),
    }
}

/// Polls the run files; `wake` re-reads at once (after a command).
pub(crate) async fn run(sink: Sink, wake: Arc<Notify>) {
    let mut last: Option<Tlp> = None;
    loop {
        let st = read();
        if last.as_ref() != Some(&st) {
            sink(Update::Tlp(st.clone()));
            last = Some(st);
        }
        tokio::select! {
            _ = tokio::time::sleep(POLL) => {}
            _ = wake.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_run_files() {
        assert_eq!(parse(None, None), Tlp::default());
        let t = parse(Some("1 0\n"), None);
        assert_eq!(t, Tlp { available: true, profile: Some(Profile::Balanced), on_ac: Some(true), manual: None });
        let t = parse(Some("2 1"), Some("2\n"));
        assert_eq!((t.profile, t.on_ac, t.manual), (Some(Profile::PowerSaver), Some(false), Some(Profile::PowerSaver)));
        let t = parse(Some("255 128"), Some("x"));
        assert_eq!((t.available, t.profile, t.on_ac, t.manual), (true, None, None, None));
    }

    #[test]
    fn maps_pkexec_failures() {
        assert_eq!(failure(Some(0), ""), None);
        assert_eq!(failure(Some(126), "dismissed"), None);
        assert!(failure(Some(127), "Error executing command as another user: No authentication agent found.").unwrap().contains("agent"));
        assert_eq!(failure(Some(127), "Not authorized").as_deref(), Some("Not authorised by polkit."));
        assert_eq!(failure(Some(1), "a\nError: bad").as_deref(), Some("Error: bad"));
        assert!(failure(None, "").is_some());
    }
}
