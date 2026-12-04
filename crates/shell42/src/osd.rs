//! On-screen display: a click-through pill near the bottom of the focused output showing a
//! level (volume, mic, brightness) or a state (caps lock). Created on demand, destroyed on timeout.

use ui::{Anchor, Canvas, Corners, Font, KeyboardMode, Layer, LayerSpec, Rect, SurfaceId, TextEngine};

pub const W: f32 = 400.0;
pub const H: f32 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Volume,
    Mic,
    Brightness,
    CapsLock,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Mic => "mic",
            Self::Brightness => "brightness",
            Self::CapsLock => "capslock",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub kind: Kind,
    /// 0..=1 (may exceed 1 for boosted volume); on/off for caps lock.
    pub value: f32,
    pub muted: bool,
    /// Mic muted indicator on the volume OSD (as in the QML version).
    pub mic_muted: bool,
}

pub struct Osd {
    pub shown: Shown,
    pub surface: SurfaceId,
    pub output: String,
    pub serial: u64,
}

pub fn spec(out_h: f32, offset: f32) -> LayerSpec {
    LayerSpec {
        namespace: "shell42-osd".into(),
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM,
        size: (W as u32, H as u32),
        exclusive_zone: 0,
        margin: (0, 0, (out_h * offset.clamp(0.0, 0.9)).round() as i32, 0),
        keyboard: KeyboardMode::None,
        solid: false,
    }
}

fn glyph(s: &Shown) -> &'static str {
    match s.kind {
        Kind::Volume if s.muted || s.value <= 0.0 => "\u{f075f}",
        Kind::Volume if s.value < 0.34 => "\u{f057f}",
        Kind::Volume if s.value < 0.67 => "\u{f0580}",
        Kind::Volume => "\u{f057e}",
        Kind::Mic if s.muted || s.value <= 0.0 => "\u{f036d}",
        Kind::Mic => "\u{f036c}",
        Kind::Brightness if s.value < 0.34 => "\u{f00de}",
        Kind::Brightness if s.value < 0.67 => "\u{f00df}",
        Kind::Brightness => "\u{f00e0}",
        Kind::CapsLock => "\u{f0632}",
    }
}

pub fn paint(s: &Shown, cfg: &config::Config, text: &mut TextEngine, c: &mut Canvas) {
    let t = &cfg.theme;
    let (w, h) = c.size();
    c.fill_rrect(Rect::new(0.0, 0.0, w, h), Corners::all(h / 2.0), t.bg_dark.with_alpha(0.85));
    let icon = Font::new(&cfg.general.icon_font, 26.0);
    let font = Font::new(&cfg.general.font, cfg.general.font_size);
    let off = s.muted || (s.kind == Kind::CapsLock && s.value <= 0.0);
    let gl = text.layout(glyph(s), &icon);
    c.text(text, &gl, 16.0, (h - gl.height) / 2.0, if off { t.fg_muted } else { t.fg });
    let x0 = 16.0 + gl.width + 14.0;
    if s.kind == Kind::CapsLock {
        let l = text.layout(if off { "Caps Lock off" } else { "Caps Lock on" }, &font);
        c.text(text, &l, x0, (h - l.height) / 2.0, if off { t.fg_muted } else { t.fg });
        return;
    }
    let pct = text.layout(&format!("{:.0}%", s.value * 100.0), &font);
    let pw = text.layout("100%", &font).width;
    let mut right = w - 18.0;
    if s.mic_muted {
        let ml = text.layout("\u{f036d}", &Font::new(&cfg.general.icon_font, 20.0));
        right -= ml.width;
        c.text(text, &ml, right, (h - ml.height) / 2.0, t.red);
        right -= 10.0;
    }
    c.text(text, &pct, right - pw + (pw - pct.width), (h - pct.height) / 2.0, if off { t.fg_muted } else { t.fg });
    right -= pw + 12.0;
    let track = Rect::new(x0, (h - 10.0) / 2.0, (right - x0).max(10.0), 10.0);
    c.fill_rrect(track, Corners::all(5.0), t.muted);
    let fw = (track.w * s.value.clamp(0.0, 1.0)).max(if s.value > 0.0 { 10.0 } else { 0.0 });
    if fw > 0.0 {
        c.fill_rrect(Rect::new(track.x, track.y, fw, track.h), Corners::all(5.0), if off { t.fg_muted } else { t.blue });
    }
}

/// Which audio change (if any) deserves an OSD: same default node, changed volume or mute.
pub fn audio_change(old: &services::audio::AudioState, new: &services::audio::AudioState) -> Option<Kind> {
    let changed = |a: Option<&services::audio::Node>, b: Option<&services::audio::Node>| match (a, b) {
        (Some(a), Some(b)) => a.id == b.id && ((a.volume - b.volume).abs() > 0.001 || a.mute != b.mute),
        _ => false,
    };
    if !old.available {
        return None;
    }
    if changed(old.sink(), new.sink()) {
        Some(Kind::Volume)
    } else if changed(old.source(), new.source()) {
        Some(Kind::Mic)
    } else {
        None
    }
}

/// Caps lock LED state from sysfs (`None` without such an LED).
pub fn capslock() -> Option<bool> {
    let rd = std::fs::read_dir("/sys/class/leds").ok()?;
    let mut any = None;
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().ends_with("::capslock") {
            let on = std::fs::read_to_string(e.path().join("brightness")).ok()?.trim() != "0";
            any = Some(any.unwrap_or(false) || on);
        }
    }
    any
}
