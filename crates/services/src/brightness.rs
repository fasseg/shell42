//! Backlight: read from sysfs, written through logind (works without root).

use std::path::Path;
use zbus::{Connection, proxy};

const SYS: &str = "/sys/class/backlight";

#[proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1/session/auto"
)]
trait Session {
    fn set_brightness(&self, subsystem: &str, name: &str, brightness: u32) -> zbus::Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlight {
    /// sysfs device name, e.g. `intel_backlight`.
    pub name: String,
    pub cur: u32,
    pub max: u32,
}

impl Backlight {
    /// 0.0..=1.0.
    pub fn frac(&self) -> f32 {
        if self.max == 0 { 0.0 } else { self.cur.min(self.max) as f32 / self.max as f32 }
    }
}

pub fn read() -> Option<Backlight> {
    read_from(Path::new(SYS))
}

/// Best device under `dir`: firmware > platform > raw, then by name.
pub fn read_from(dir: &Path) -> Option<Backlight> {
    let num = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).ok()?.trim().parse::<u32>().ok();
    let mut devs: Vec<(u8, Backlight)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().into_string().ok()?;
            let rank = match std::fs::read_to_string(p.join("type")).ok().as_deref().map(str::trim) {
                Some("firmware") => 0,
                Some("platform") => 1,
                Some("raw") => 2,
                _ => 3,
            };
            let max = num(&p, "max_brightness").filter(|m| *m > 0)?;
            let cur = num(&p, "brightness")?;
            Some((rank, Backlight { name, cur, max }))
        })
        .collect();
    devs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    devs.into_iter().next().map(|d| d.1)
}

/// Sets the raw value (clamped to max) via logind's session object.
pub async fn set(b: &Backlight, value: u32) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    SessionProxy::new(&conn).await?.set_brightness("backlight", &b.name, value.min(b.max)).await
}

/// Target value for a `percent` step of max: moves at least 1 unit, never below 1 when stepping
/// down from a lit panel, clamped to max.
pub fn step(b: &Backlight, percent: i32) -> u32 {
    let cur = b.cur.min(b.max);
    if percent == 0 || b.max == 0 {
        return cur;
    }
    let delta = (u64::from(b.max) * u64::from(percent.unsigned_abs()) + 50) / 100;
    let delta = u32::try_from(delta).unwrap_or(u32::MAX).max(1);
    if percent > 0 { cur.saturating_add(delta).min(b.max) } else { cur.saturating_sub(delta).max(cur.min(1)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bl(cur: u32, max: u32) -> Backlight {
        Backlight { name: "x".into(), cur, max }
    }

    #[test]
    fn step_up_down() {
        assert_eq!(step(&bl(100, 255), 5), 113);
        assert_eq!(step(&bl(100, 255), -5), 87);
        assert_eq!(step(&bl(250, 255), 5), 255);
        assert_eq!(step(&bl(255, 255), 5), 255);
        assert_eq!(step(&bl(100, 255), 0), 100);
        assert_eq!(step(&bl(50, 100), 1000), 100);
    }

    #[test]
    fn step_min_one_unit() {
        assert_eq!(step(&bl(3, 10), 1), 4);
        assert_eq!(step(&bl(3, 10), -1), 2);
    }

    #[test]
    fn step_never_off() {
        assert_eq!(step(&bl(5, 255), -10), 1);
        assert_eq!(step(&bl(1, 255), -10), 1);
        assert_eq!(step(&bl(0, 255), -10), 0);
        assert_eq!(step(&bl(0, 255), 10), 26);
        assert_eq!(step(&bl(50, 100), i32::MIN), 1);
    }

    #[test]
    fn frac() {
        assert_eq!(bl(50, 100).frac(), 0.5);
        assert_eq!(bl(500, 100).frac(), 1.0);
        assert_eq!(bl(1, 0).frac(), 0.0);
    }

    #[test]
    fn prefers_firmware() {
        let d = tempfile::tempdir().unwrap();
        for (name, ty, cur, max) in [("a_raw", "raw", "10", "100"), ("z_fw", "firmware", "7\n", "20\n"), ("b_plat", "platform", "1", "2")] {
            let p = d.path().join(name);
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("type"), ty).unwrap();
            std::fs::write(p.join("brightness"), cur).unwrap();
            std::fs::write(p.join("max_brightness"), max).unwrap();
        }
        assert_eq!(read_from(d.path()), Some(Backlight { name: "z_fw".into(), cur: 7, max: 20 }));
        std::fs::remove_dir_all(d.path().join("z_fw")).unwrap();
        assert_eq!(read_from(d.path()).unwrap().name, "b_plat");
        assert!(read_from(&d.path().join("missing")).is_none());
    }
}
