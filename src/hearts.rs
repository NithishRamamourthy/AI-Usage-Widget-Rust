// Tamagotchi-style 3 pixel hearts (6 halves) showing remaining limit health.
// Ported 1:1 from lib/hearts.ps1.

use crate::theme::Color;

pub const HEART_PX: f32 = 1.45;
pub const HEART_ROWS: &[&str] = &[
    ".##.##.",
    "#######",
    "#######",
    ".#####.",
    "..###..",
    "...#...",
];
pub const HEART_ON: Color = Color::rgb(0xF8, 0x71, 0x71);
pub const HEART_OFF: Color = Color::rgb(0x3F, 0x3F, 0x46);

#[derive(Clone, Copy, Debug)]
pub struct HealthTier {
    pub speed: f32,
    pub sweat: bool,
    pub eyes_override: Option<&'static str>,
}

pub fn health_tier(halves: u8) -> HealthTier {
    match halves {
        6 => HealthTier { speed: 1.25, sweat: false, eyes_override: None },
        5 => HealthTier { speed: 1.00, sweat: false, eyes_override: None },
        4 => HealthTier { speed: 0.90, sweat: false, eyes_override: None },
        3 => HealthTier { speed: 0.78, sweat: false, eyes_override: Some("focus") },
        2 => HealthTier { speed: 0.58, sweat: true, eyes_override: Some("focus") },
        1 => HealthTier { speed: 0.38, sweat: true, eyes_override: Some("blink") },
        _ => HealthTier { speed: 0.00, sweat: false, eyes_override: None },
    }
}

pub fn heart_halves(pct: Option<f64>, force_mood: Option<&str>) -> u8 {
    if force_mood == Some("dead") {
        return 0;
    }
    let Some(p) = pct else {
        return 6;
    };
    let h = ((100.0 - p).max(0.0) * 6.0 / 100.0).ceil() as i32;
    h.clamp(0, 6) as u8
}

pub fn heart_beat_scale(halves: u8, tick: u64) -> f32 {
    if halves > 0 && halves <= 2 {
        match tick % 12 {
            0 => 1.28,
            1 => 1.14,
            _ => 1.0,
        }
    } else {
        1.0
    }
}

pub fn heart_tooltip(pct: f64, halves: u8) -> String {
    let rem = (100.0 - pct).round().max(0.0) as i32;
    format!("Remaining limit health: {}% ({}/6)", rem, halves)
}

#[derive(Clone, Copy, Debug)]
pub struct PixelRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn heart_rects(max_col: usize, px: f32) -> Vec<PixelRect> {
    let mut out = Vec::new();
    for (y, row) in HEART_ROWS.iter().enumerate() {
        let bytes = row.as_bytes();
        let mut x = 0;
        let lim = (max_col + 1).min(bytes.len());
        while x < lim {
            if bytes[x] != b'#' {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < lim && bytes[x] == b'#' {
                x += 1;
            }
            out.push(PixelRect {
                x: x0 as f32 * px,
                y: y as f32 * px,
                w: (x - x0) as f32 * px,
                h: px,
            });
        }
    }
    out
}
