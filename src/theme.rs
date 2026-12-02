use crate::config::Config;
use crate::log::write_log;
use chrono::{Datelike, Local};
use indexmap::IndexMap;
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self::argb(0, 0, 0, 0);
    pub const WHITE: Self = Self::argb(255, 255, 255, 255);
    pub const GREY: Self = Self::argb(255, 113, 113, 122);

    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self { a, r, g, b }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { a: 255, r, g, b }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self {
            a,
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }

    pub const fn to_argb_u32(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub fn to_f32_rgba(self) -> (f32, f32, f32, f32) {
        (
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        )
    }
}

static BAD_COLORS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub fn parse_hex_color(hex: &str) -> Option<Color> {
    let s = hex.trim().trim_start_matches('#');
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some(Color::argb(255, r, g, b))
        }
        8 => {
            let a = u8::from_str_radix(&s[0..2], 16).ok()?;
            let r = u8::from_str_radix(&s[2..4], 16).ok()?;
            let g = u8::from_str_radix(&s[4..6], 16).ok()?;
            let b = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some(Color::argb(a, r, g, b))
        }
        _ => None,
    }
}

pub fn parse_hex_or(hex: &str, fallback: Color) -> Color {
    if hex.trim().is_empty() {
        return fallback;
    }
    if let Some(c) = parse_hex_color(hex) {
        return c;
    }
    if let Ok(mut guard) = BAD_COLORS.lock() {
        let set = guard.get_or_insert_with(HashSet::new);
        if set.insert(hex.to_string()) {
            write_log("theme", &format!("invalid colour '{hex}'; using fallback"));
        }
    }
    fallback
}

pub fn color_or_grey(hex: &str, _caller: &str) -> Color {
    parse_hex_or(hex, Color::GREY)
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ThemeDef {
    pub id: String,
    pub surface: Color,
    pub border: Color,
    pub accent: Color,
    pub scene: String,
    pub pattern: String,
    pub pattern_color: Color,
}

#[derive(Deserialize)]
struct CustomThemeJson {
    bg: Option<String>,
    surface: Option<String>,
    border: Option<String>,
    accent: Option<String>,
    scene: Option<String>,
    pattern: Option<String>,
    #[serde(rename = "patternColor")]
    pattern_color: Option<String>,
}

pub fn built_in_themes() -> IndexMap<String, ThemeDef> {
    let raw = [
        ("classic", "#FF1A1A1E", "#33FFFFFF", "#FF60A5FA", ""),
        ("oled", "#FF000000", "#2EFFFFFF", "#FF60A5FA", ""),
        ("midnight", "#FF0F172A", "#3838BDF8", "#FF38BDF8", ""),
        ("mocha", "#FF1E1E2E", "#33CDD6F4", "#FF89B4FA", ""),
        ("forest", "#FF111814", "#335EEAD4", "#FF5EEAD4", ""),
        ("space", "#FF0E0820", "#38A78BFA", "#FFA78BFA", "space"),
        ("ocean", "#FF0A2236", "#3822D3EE", "#FF22D3EE", "ocean"),
        ("halloween", "#FF1C1326", "#38F97316", "#FFF97316", "halloween"),
        ("christmas", "#FF231317", "#387DD3FC", "#FF7DD3FC", "christmas"),
        ("cyberpunk", "#FF0C0B16", "#4000E5FF", "#FF00E5FF", "cyberpunk"),
    ];
    let mut map = IndexMap::new();
    for (id, surface, border, accent, scene) in raw {
        map.insert(
            id.to_string(),
            ThemeDef {
                id: id.to_string(),
                surface: color_or_grey(surface, "built_in"),
                border: color_or_grey(border, "built_in"),
                accent: color_or_grey(accent, "built_in"),
                scene: scene.to_string(),
                pattern: String::new(),
                pattern_color: Color::argb(0x14, 0xFF, 0xFF, 0xFF),
            },
        );
    }
    map
}

pub fn load_all_themes(root: &Path) -> IndexMap<String, ThemeDef> {
    let mut all = built_in_themes();
    let dir = root.join("themes");
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if stem.eq_ignore_ascii_case("custom-example") {
                continue;
            }
            if let Ok(txt) = fs::read_to_string(&path) {
                if let Ok(j) = serde_json::from_str::<CustomThemeJson>(txt.trim_start_matches('\u{feff}')) {
                    let id = stem.to_ascii_lowercase();
                    let surf_s = j.surface.as_deref().or(j.bg.as_deref()).unwrap_or("#FF1A1A1E");
                    all.insert(
                        id.clone(),
                        ThemeDef {
                            id,
                            surface: color_or_grey(surf_s, "custom_theme"),
                            border: color_or_grey(j.border.as_deref().unwrap_or("#33FFFFFF"), "custom_theme"),
                            accent: color_or_grey(j.accent.as_deref().unwrap_or("#FF60A5FA"), "custom_theme"),
                            scene: j.scene.unwrap_or_default(),
                            pattern: j.pattern.unwrap_or_default(),
                            pattern_color: color_or_grey(
                                j.pattern_color.as_deref().unwrap_or("#14FFFFFF"),
                                "custom_theme",
                            ),
                        },
                    );
                }
            }
        }
    }
    all
}

pub fn effective_theme_id(cfg: &Config) -> String {
    let t = cfg.theme.trim().to_ascii_lowercase();
    if t == "season" {
        let now = Local::now();
        let m = now.month();
        let d = now.day();
        if m == 9 || m == 10 {
            return "halloween".into();
        }
        if m == 11 || m == 12 || (m == 1 && d <= 14) {
            return "christmas".into();
        }
        return "classic".into();
    }
    t
}

pub fn resolve_theme(root: &Path, cfg: &Config) -> ThemeDef {
    let id = effective_theme_id(cfg);
    let mut all = load_all_themes(root);
    all.swap_remove(&id)
        .or_else(|| all.swap_remove("classic"))
        .unwrap_or(ThemeDef {
            id: "classic".into(),
            surface: Color::rgb(0x1A, 0x1A, 0x1E),
            border: Color::argb(0x33, 0xFF, 0xFF, 0xFF),
            accent: Color::rgb(0x60, 0xA5, 0xFA),
            scene: String::new(),
            pattern: String::new(),
            pattern_color: Color::TRANSPARENT,
        })
}

pub fn app_auto_surface(app_id: &str) -> (Color, Color) {
    match app_id {
        "codex" => (
            Color::rgb(0x13, 0x1B, 0x18),
            Color::argb(0x33, 0x34, 0xD3, 0x99),
        ),
        "antigravity" => (
            Color::rgb(0x16, 0x14, 0x24),
            Color::argb(0x38, 0xA7, 0x8B, 0xFA),
        ),
        "openchamber" => (
            Color::rgb(0x1D, 0x18, 0x14),
            Color::argb(0x38, 0xF5, 0x9E, 0x0B),
        ),
        _ => (
            Color::rgb(0x1A, 0x1A, 0x1E),
            Color::argb(0x33, 0xFF, 0xFF, 0xFF),
        ),
    }
}

pub fn level_color(pct: f64) -> Option<Color> {
    if pct >= 85.0 {
        Some(Color::rgb(0xF8, 0x71, 0x71))
    } else if pct >= 65.0 {
        Some(Color::rgb(0xFB, 0xBF, 0x24))
    } else {
        None
    }
}
