//! Batteries of devices behind a Logi Bolt receiver, read over HID++ 2.0 on the receiver's
//! hidraw node (the kernel does not drive Bolt, so UPower never sees them).
//!
//! HID++ traps kept from the shell version:
//! - one `write` per report, exactly 7 (short, 0x10) or 20 (long, 0x11) bytes;
//! - replies interleave with notifications: match device index, feature index and
//!   function/software id, and treat `0xff`/`0x8f` with our feature index as an error;
//! - a sleeping device simply does not answer: keep its last reading, mark it offline.
//!
//! Access needs `dist/udev/70-shell42-logitech.rules` (uaccess on interface 2 only).

use crate::runtime::{Sink, Update};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

const SWID: u8 = 0x0b;
const TIMEOUT: Duration = Duration::from_secs(3);
/// Report descriptor prefix of the HID++ vendor collection (usage page 0xff00, report 0x10).
const HIDPP_DESC: [u8; 9] = [0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x10];

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// Receiver slot (1..6).
    pub index: u8,
    pub kind: String,
    pub name: String,
    pub pct: u8,
    /// Level-only battery: `pct` is an estimate.
    pub approx: bool,
    pub state: String,
    pub online: bool,
    /// Unix time of the last successful reading.
    pub seen: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogiState {
    pub devices: Vec<Device>,
    /// A receiver exists but its HID++ node is not readable (udev rule missing).
    pub no_access: bool,
}

impl Device {
    pub fn glyph(&self) -> &'static str {
        match self.kind.as_str() {
            "keyboard" => "\u{f030c}",
            "mouse" | "trackball" => "\u{f037d}",
            "touchpad" => "\u{f07f8}",
            "headset" => "\u{f02cb}",
            "gamepad" => "\u{f0297}",
            "presenter" => "\u{f040a}",
            _ => "\u{f0079}",
        }
    }
}

/// Builds a request report.
pub fn packet(long: bool, dev: u8, feat: u8, func: u8, params: &[u8]) -> Vec<u8> {
    let mut p = vec![if long { 0x11 } else { 0x10 }, dev, feat, (func << 4) | SWID];
    p.extend_from_slice(params);
    p.resize(if long { 20 } else { 7 }, 0);
    p
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Ok,
    Error,
    Other,
}

/// Classifies a report read back for a request (`req` = the request packet).
pub fn classify(req: &[u8], r: &[u8]) -> Reply {
    if r.len() < 4 || r[1] != req[1] {
        return Reply::Other;
    }
    if r[2] == req[2] && r[3] == req[3] {
        return Reply::Ok;
    }
    if (r[2] == 0xff || r[2] == 0x8f) && r[3] == req[2] {
        return Reply::Error;
    }
    Reply::Other
}

/// Battery from feature 0x1004 (unified battery) function 1 reply.
pub fn unified_battery(r: &[u8]) -> (u8, bool, &'static str) {
    let (mut pct, mut approx) = (r[4], false);
    if pct == 0 {
        approx = true;
        let lv = r[5];
        pct = if lv & 8 != 0 {
            80
        } else if lv & 4 != 0 {
            40
        } else if lv & 2 != 0 {
            15
        } else {
            5
        };
    }
    let st = match r[6] {
        0 => "discharging",
        1 | 2 => "charging",
        3 => "full",
        4 => "error",
        _ => "unknown",
    };
    (pct, approx, st)
}

/// Battery from feature 0x1000 (battery status) function 0 reply.
pub fn legacy_battery(r: &[u8]) -> (u8, bool, &'static str) {
    let st = match r[6] {
        0 => "discharging",
        1 | 2 | 4 => "charging",
        3 => "full",
        5 | 6 => "error",
        _ => "unknown",
    };
    (r[4], false, st)
}

pub fn kind_name(t: u8) -> &'static str {
    match t {
        0 | 2 => "keyboard",
        3 => "mouse",
        4 => "touchpad",
        5 => "trackball",
        1 | 6 => "presenter",
        8 => "headset",
        10..=12 => "gamepad",
        _ => "other",
    }
}

struct Hidpp {
    fd: AsyncFd<std::fs::File>,
}

impl Hidpp {
    fn open(path: &Path) -> std::io::Result<Self> {
        let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        // SAFETY: the `File` owns its descriptor and is moved into the `AsyncFd`, so the fd
        // stays open and refers to the same file until the `AsyncFd` drops it.
        let fd = unsafe { AsyncFd::register_with_interest(f, Interest::READABLE) }.map_err(|e| e.into_parts().1)?;
        Ok(Self { fd })
    }

    fn write(&self, p: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let n = (&*self.fd.get_ref()).write(p)?;
        if n != p.len() {
            return Err(std::io::Error::other("short write"));
        }
        Ok(())
    }

    async fn read(&self) -> std::io::Result<Vec<u8>> {
        use std::io::Read;
        loop {
            let mut guard = self.fd.readable().await?;
            let mut buf = [0u8; 20];
            match guard.try_io(|f| (&*f.get_ref()).read(&mut buf)) {
                Ok(r) => return r.map(|n| buf[..n].to_vec()),
                Err(_would_block) => continue,
            }
        }
    }

    /// One request/reply; `None` on error or timeout.
    async fn call(&self, long: bool, dev: u8, feat: u8, func: u8, params: &[u8]) -> Option<Vec<u8>> {
        let req = packet(long, dev, feat, func, params);
        if self.write(&req).is_err() {
            tokio::time::sleep(Duration::from_millis(200)).await;
            self.write(&req).ok()?;
        }
        for _ in 0..8 {
            let r = tokio::time::timeout(TIMEOUT, self.read()).await.ok()?.ok()?;
            match classify(&req, &r) {
                Reply::Ok if r.len() >= 7 => return Some(r),
                Reply::Error => return None,
                _ => {}
            }
        }
        None
    }

    async fn feature(&self, dev: u8, id: u16) -> Option<u8> {
        let r = self.call(true, dev, 0, 0, &id.to_be_bytes()).await?;
        (r[4] != 0).then_some(r[4])
    }

    async fn battery(&self, dev: u8) -> Option<(u8, bool, &'static str)> {
        if let Some(i) = self.feature(dev, 0x1004).await
            && let Some(r) = self.call(true, dev, i, 1, &[]).await
        {
            return Some(unified_battery(&r));
        }
        let i = self.feature(dev, 0x1000).await?;
        let r = self.call(true, dev, i, 0, &[]).await?;
        Some(legacy_battery(&r))
    }

    async fn info(&self, dev: u8) -> (String, String) {
        let Some(i) = self.feature(dev, 0x0005).await else { return ("other".into(), String::new()) };
        let mut name = Vec::new();
        if let Some(r) = self.call(true, dev, i, 0, &[]).await {
            let len = r[4] as usize;
            'outer: while name.len() < len {
                let Some(r) = self.call(true, dev, i, 1, &[name.len() as u8]).await else { break };
                for &c in &r[4..] {
                    if name.len() >= len || c == 0 {
                        break 'outer;
                    }
                    name.push(if c == 9 { b' ' } else { c });
                }
            }
        }
        let kind = match self.call(true, dev, i, 2, &[]).await {
            Some(r) => kind_name(r[4]).to_owned(),
            None => "other".into(),
        };
        (kind, String::from_utf8_lossy(&name).into_owned())
    }
}

/// HID++ nodes of Logitech receivers driven by hid-generic.
fn receivers() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/hidraw") else { return out };
    for e in rd.flatten() {
        let Ok(dev) = std::fs::canonicalize(e.path().join("device")) else { continue };
        let id = dev.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
        if !id.starts_with("0003:046D:") {
            continue;
        }
        let driver = std::fs::canonicalize(dev.join("driver")).ok().and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()));
        if driver.as_deref() != Some("hid-generic") {
            continue;
        }
        let Ok(desc) = std::fs::read(dev.join("report_descriptor")) else { continue };
        if desc.starts_with(&HIDPP_DESC) {
            out.push(PathBuf::from("/dev").join(e.file_name()));
        }
    }
    out.sort();
    out
}

/// Reads every paired device once.
async fn probe() -> (Vec<Device>, bool) {
    let mut devices = Vec::new();
    let mut no_access = false;
    let now = crate::claude::now_unix();
    for path in receivers() {
        let h = match Hidpp::open(&path) {
            Ok(h) => h,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                no_access = true;
                continue;
            }
            Err(e) => {
                log::debug!("{}: {e}", path.display());
                continue;
            }
        };
        for dev in 1..=6u8 {
            // Short ping (root feature, getProtocolVersion): HID++ 1.0 devices have no features.
            let Some(r) = h.call(false, dev, 0, 1, &[]).await else { continue };
            if r[4] < 2 {
                continue;
            }
            let Some((pct, approx, state)) = h.battery(dev).await else { continue };
            let (kind, name) = h.info(dev).await;
            devices.push(Device { index: dev, kind, name, pct, approx, state: state.into(), online: true, seen: now });
        }
    }
    (devices, no_access)
}

/// Merges a fresh probe into the previous state: devices that did not answer stay,
/// marked offline, with their last reading.
pub fn merge(old: &[Device], fresh: Vec<Device>) -> Vec<Device> {
    let mut out = fresh;
    for o in old {
        if !out.iter().any(|d| d.index == o.index && d.name == o.name) {
            out.push(Device { online: false, ..o.clone() });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub(crate) async fn run(sink: Sink, trigger: std::sync::Arc<tokio::sync::Notify>, interval: Duration) {
    if receivers().is_empty() {
        return;
    }
    let mut st = LogiState::default();
    loop {
        let (fresh, no_access) = probe().await;
        let next = LogiState { devices: merge(&st.devices, fresh), no_access };
        if next != st {
            st = next;
            sink(Update::Logi(st.clone()));
        }
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = trigger.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_lengths() {
        assert_eq!(packet(false, 1, 0, 1, &[]), [0x10, 1, 0, 0x1b, 0, 0, 0]);
        let p = packet(true, 2, 0, 0, &[0x10, 0x04]);
        assert_eq!(p.len(), 20);
        assert_eq!(&p[..6], &[0x11, 2, 0, 0x0b, 0x10, 0x04]);
    }

    #[test]
    fn classifies_replies() {
        let req = packet(true, 2, 5, 1, &[]);
        let mut ok = req.clone();
        ok[4] = 77;
        assert_eq!(classify(&req, &ok), Reply::Ok);
        assert_eq!(classify(&req, &[0x11, 2, 0xff, 5, 1, 0, 0]), Reply::Error);
        assert_eq!(classify(&req, &[0x11, 3, 5, 0x1b, 0, 0, 0]), Reply::Other);
        // A notification from the same device with another feature.
        assert_eq!(classify(&req, &[0x11, 2, 4, 0x00, 0, 0, 0]), Reply::Other);
    }

    #[test]
    fn batteries() {
        assert_eq!(unified_battery(&[0x11, 1, 4, 0x1b, 64, 0, 0]), (64, false, "discharging"));
        assert_eq!(unified_battery(&[0x11, 1, 4, 0x1b, 0, 4, 1]), (40, true, "charging"));
        assert_eq!(legacy_battery(&[0x11, 1, 4, 0x0b, 90, 0, 3]), (90, false, "full"));
    }

    #[test]
    fn keeps_offline_devices() {
        let d = |i, on| Device { index: i, kind: "mouse".into(), name: format!("d{i}"), pct: 50, approx: false, state: "x".into(), online: on, seen: 1 };
        let m = merge(&[d(1, true), d(2, true)], vec![d(1, true)]);
        assert_eq!(m.len(), 2);
        assert!(m[0].online && !m[1].online);
    }
}
