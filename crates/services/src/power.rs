//! Batteries via UPower: the laptop battery for the bar, peripherals for the battery popup.

use crate::runtime::{Sink, Update, next_burst};
use std::time::Duration;
use zbus::proxy::CacheProperties;
use zbus::OwnedObjectPath;
use zbus::{Connection, MatchRule, MessageStream, proxy};

#[proxy(
    interface = "org.freedesktop.UPower",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower"
)]
trait UPower {
    fn enumerate_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    #[zbus(property)]
    fn on_battery(&self) -> zbus::Result<bool>;
}

#[proxy(interface = "org.freedesktop.UPower.Device", default_service = "org.freedesktop.UPower")]
trait Device {
    #[zbus(property)]
    fn native_path(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn model(&self) -> zbus::Result<String>;
    #[zbus(property, name = "Type")]
    fn kind(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn power_supply(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn time_to_empty(&self) -> zbus::Result<i64>;
    #[zbus(property)]
    fn time_to_full(&self) -> zbus::Result<i64>;
    #[zbus(property)]
    fn energy_rate(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn energy(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn energy_full(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn energy_full_design(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn capacity(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn voltage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn technology(&self) -> zbus::Result<u32>;
}

/// UPower device state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Unknown,
    Charging,
    Discharging,
    Empty,
    Full,
    PendingCharge,
    PendingDischarge,
}

impl From<u32> for ChargeState {
    fn from(v: u32) -> Self {
        match v {
            1 => Self::Charging,
            2 => Self::Discharging,
            3 => Self::Empty,
            4 => Self::Full,
            5 => Self::PendingCharge,
            6 => Self::PendingDischarge,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Battery {
    pub native_path: String,
    pub model: String,
    /// UPower device type (2 battery, 5 mouse, 6 keyboard, 17 headset, …).
    pub kind: u32,
    /// 0..100.
    pub percentage: f64,
    pub state: ChargeState,
    pub time_to_empty: i64,
    pub time_to_full: i64,
    /// Watts.
    pub energy_rate: f64,
    /// Wh.
    pub energy: f64,
    pub energy_full: f64,
    pub energy_full_design: f64,
    /// Health 0..100.
    pub capacity: f64,
    pub voltage: f64,
    pub technology: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PowerState {
    /// The system battery (`PowerSupply && Type == Battery`), absent on a desktop.
    pub laptop: Option<Battery>,
    /// Devices that are not a power supply: Bluetooth mice, keyboards, headsets, …
    pub peripherals: Vec<Battery>,
    pub on_battery: bool,
}

async fn read_device(conn: &Connection, path: OwnedObjectPath) -> zbus::Result<Option<(bool, Battery)>> {
    let d = DeviceProxy::builder(conn).path(path).cache_properties(CacheProperties::No).build().await?;
    if !d.is_present().await.unwrap_or(false) {
        return Ok(None);
    }
    let kind = d.kind().await?;
    // 1 = line power: not a battery.
    if kind == 1 {
        return Ok(None);
    }
    let b = Battery {
        native_path: d.native_path().await.unwrap_or_default(),
        model: d.model().await.unwrap_or_default(),
        kind,
        percentage: d.percentage().await.unwrap_or(0.0),
        state: d.state().await.unwrap_or(0).into(),
        time_to_empty: d.time_to_empty().await.unwrap_or(0),
        time_to_full: d.time_to_full().await.unwrap_or(0),
        energy_rate: d.energy_rate().await.unwrap_or(0.0),
        energy: d.energy().await.unwrap_or(0.0),
        energy_full: d.energy_full().await.unwrap_or(0.0),
        energy_full_design: d.energy_full_design().await.unwrap_or(0.0),
        capacity: d.capacity().await.unwrap_or(0.0),
        voltage: d.voltage().await.unwrap_or(0.0),
        technology: d.technology().await.unwrap_or(0),
    };
    Ok(Some((d.power_supply().await.unwrap_or(false), b)))
}

async fn snapshot(conn: &Connection) -> zbus::Result<PowerState> {
    let up = UPowerProxy::builder(conn).cache_properties(CacheProperties::No).build().await?;
    let mut st = PowerState { on_battery: up.on_battery().await.unwrap_or(false), ..Default::default() };
    for path in up.enumerate_devices().await? {
        match read_device(conn, path).await {
            Ok(Some((true, b))) if b.kind == 2 && st.laptop.is_none() => st.laptop = Some(b),
            Ok(Some((false, b))) => st.peripherals.push(b),
            Ok(_) => {}
            Err(e) => log::debug!("upower device: {e}"),
        }
    }
    st.peripherals.sort_by(|a, b| a.model.cmp(&b.model));
    Ok(st)
}

pub(crate) async fn run(sink: Sink) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.UPower")
        .build()?;
    let mut stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut last = None;
    loop {
        let st = snapshot(&conn).await?;
        if last.as_ref() != Some(&st) {
            sink(Update::Power(st.clone()));
            last = Some(st);
        }
        if !next_burst(&mut stream, Duration::from_millis(250)).await {
            return Ok(());
        }
    }
}

/// Bar glyph for a battery level (Material Design Icons via Nerd Font).
pub fn battery_glyph(pct: f64, charging: bool) -> &'static str {
    if charging {
        return "\u{f0084}";
    }
    // <10, ≥10, ≥20 … ≥80, ≥90 (and 100).
    const STEPS: [&str; 11] = [
        "\u{f007a}", "\u{f007b}", "\u{f007c}", "\u{f007d}", "\u{f007e}", "\u{f007f}", "\u{f0080}", "\u{f0081}",
        "\u{f0082}", "\u{f0079}", "\u{f0079}",
    ];
    STEPS[((pct / 10.0).floor() as usize).min(10)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs() {
        assert_eq!(battery_glyph(5.0, false), "\u{f007a}");
        assert_eq!(battery_glyph(85.0, false), "\u{f0082}");
        assert_eq!(battery_glyph(95.0, false), "\u{f0079}");
        assert_eq!(battery_glyph(100.0, false), "\u{f0079}");
        assert_eq!(battery_glyph(50.0, true), "\u{f0084}");
        assert_eq!(ChargeState::from(5), ChargeState::PendingCharge);
    }
}
