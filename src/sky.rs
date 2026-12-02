// Unified Sky, Live Weather & Animated Seasonal Scenes engine:
//   1. Real Sky: NOAA sunrise/sunset, ecliptic Moon phase sprite, twinkling stars, clouds, fog,
//      slanted rain, swaying snow, thunderstorm flashes, Open-Meteo -> met.no + ipwho.is weather.
//   2. Per-app Skies: starry, matrix, nebula, forge, ocean, cyberpunk.
//   3. Seasonal Theme Scenes: halloween, christmas, cyberpunk, space, underwater (ocean).

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike, Utc};

use crate::config::Config;
use crate::hearts::PixelRect;
use crate::theme::{effective_theme_id, Color};

#[derive(Clone, Debug)]
pub struct WeatherPlace {
    pub lat: f64,
    pub lon: f64,
    pub city: Option<String>,
}

#[derive(Clone, Debug)]
pub struct WeatherData {
    pub code: i32,
    pub temp_c: f64,
    pub wind_kmh: f64,
    pub sunrise_min: Option<f64>,
    pub sunset_min: Option<f64>,
    pub fetched_at: Instant,
}

#[derive(Clone, Copy, Debug)]
pub struct WeatherKind {
    pub name: &'static str,
    pub cover: f32,
    pub fog: bool,
    pub storm: bool,
    pub rain: usize,
    pub snow: usize,
}

pub fn weather_kind(code: i32) -> WeatherKind {
    match code {
        0 => WeatherKind { name: "Clear", cover: 0.0, fog: false, storm: false, rain: 0, snow: 0 },
        1 => WeatherKind { name: "Mostly clear", cover: 0.2, fog: false, storm: false, rain: 0, snow: 0 },
        2 => WeatherKind { name: "Partly cloudy", cover: 0.5, fog: false, storm: false, rain: 0, snow: 0 },
        3 => WeatherKind { name: "Overcast", cover: 0.85, fog: false, storm: false, rain: 0, snow: 0 },
        45 | 48 => WeatherKind { name: "Fog", cover: 0.7, fog: true, storm: false, rain: 0, snow: 0 },
        51 => WeatherKind { name: "Light drizzle", cover: 0.8, fog: false, storm: false, rain: 4, snow: 0 },
        53 | 56 => WeatherKind { name: "Drizzle", cover: 0.8, fog: false, storm: false, rain: 6, snow: 0 },
        55 | 57 => WeatherKind { name: "Heavy drizzle", cover: 0.8, fog: false, storm: false, rain: 8, snow: 0 },
        61 => WeatherKind { name: "Light rain", cover: 0.9, fog: false, storm: false, rain: 7, snow: 0 },
        63 | 66 => WeatherKind { name: "Rain", cover: 0.9, fog: false, storm: false, rain: 12, snow: 0 },
        65 | 67 => WeatherKind { name: "Heavy rain", cover: 0.9, fog: false, storm: false, rain: 16, snow: 0 },
        71 => WeatherKind { name: "Light snow", cover: 0.85, fog: false, storm: false, rain: 0, snow: 6 },
        73 | 77 => WeatherKind { name: "Snow", cover: 0.85, fog: false, storm: false, rain: 0, snow: 10 },
        75 => WeatherKind { name: "Heavy snow", cover: 0.85, fog: false, storm: false, rain: 0, snow: 14 },
        80 => WeatherKind { name: "Rain showers", cover: 0.85, fog: false, storm: false, rain: 10, snow: 0 },
        81 => WeatherKind { name: "Showers", cover: 0.85, fog: false, storm: false, rain: 16, snow: 0 },
        82 => WeatherKind { name: "Heavy showers", cover: 0.85, fog: false, storm: false, rain: 22, snow: 0 },
        85 => WeatherKind { name: "Snow showers", cover: 0.9, fog: false, storm: false, rain: 0, snow: 14 },
        86 => WeatherKind { name: "Heavy snow showers", cover: 0.9, fog: false, storm: false, rain: 0, snow: 19 },
        95 | 96 | 99 => WeatherKind { name: "Thunderstorm", cover: 1.0, fog: false, storm: true, rain: 16, snow: 0 },
        _ => WeatherKind { name: "Cloudy", cover: 0.5, fog: false, storm: false, rain: 0, snow: 0 },
    }
}

pub fn pixel_rects_from_rows(rows: &[&str], px: f32, ch: u8) -> Vec<PixelRect> {
    let mut out = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let b = row.as_bytes();
        let mut x = 0;
        while x < b.len() {
            if b[x] != ch {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < b.len() && b[x] == ch {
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

const MOON_MONTH: f64 = 29.530588853;

pub fn moon_age_days() -> f64 {
    let epoch = chrono::DateTime::parse_from_rfc3339("2000-01-01T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let d = (Utc::now() - epoch).num_seconds() as f64 / 86400.0;
    let rad = std::f64::consts::PI / 180.0;
    let g = (357.528 + 0.9856003 * d) * rad;
    let sun = 280.460 + 0.9856474 * d + 1.915 * g.sin() + 0.020 * (2.0 * g).sin();
    let lm = 218.316 + 13.176396 * d;
    let mm = (134.963 + 13.064993 * d) * rad;
    let del = (lm - (280.460 + 0.9856474 * d)) * rad;
    let moon = lm + 6.289 * mm.sin() - 1.274 * (2.0 * del - mm).sin() + 0.658 * (2.0 * del).sin()
        - 0.186 * g.sin()
        - 0.059 * (2.0 * del - 2.0 * mm).sin()
        - 0.057 * (2.0 * del - mm - g).sin();
    let e = ((moon - sun) % 360.0 + 360.0) % 360.0;
    e / 360.0 * MOON_MONTH
}

pub fn moon_info() -> (&'static str, i32) {
    const NAMES: [&str; 8] = [
        "New Moon",
        "Waxing Crescent",
        "First Quarter",
        "Waxing Gibbous",
        "Full Moon",
        "Waning Gibbous",
        "Last Quarter",
        "Waning Crescent",
    ];
    let f = moon_age_days() / MOON_MONTH;
    let idx = ((f * 8.0 + 0.5).floor() as usize) % 8;
    let lit = (((1.0 - (2.0 * std::f64::consts::PI * f).cos()) / 2.0) * 100.0).round() as i32;
    (NAMES[idx], lit)
}

pub fn moon_phase_sprites(lat: f64, px: f32) -> (Vec<PixelRect>, Vec<PixelRect>) {
    let age = moon_age_days();
    let th = 2.0 * std::f64::consts::PI * age / MOON_MONTH;
    let k = th.cos();
    let n = 7usize;
    let r = n as f64 / 2.0;
    let mut lit_rows = Vec::with_capacity(n);
    let mut dark_rows = Vec::with_capacity(n);
    for y in 0..n {
        let mut a = String::with_capacity(n);
        let mut b = String::with_capacity(n);
        for x in 0..n {
            let mut u = (x as f64 + 0.5 - r) / r;
            let v = (y as f64 + 0.5 - r) / r;
            if lat < 0.0 {
                u = -u;
            }
            let inside = (u * u + v * v) <= 1.05;
            let t = k * (1.0 - v * v).max(0.0).sqrt();
            let on = inside && if th < std::f64::consts::PI { u > t } else { u < -t };
            a.push(if on { '#' } else { '.' });
            b.push(if inside && !on { '#' } else { '.' });
        }
        lit_rows.push(a);
        dark_rows.push(b);
    }
    let lit_refs: Vec<&str> = lit_rows.iter().map(|s| s.as_str()).collect();
    let dark_refs: Vec<&str> = dark_rows.iter().map(|s| s.as_str()).collect();
    (
        pixel_rects_from_rows(&lit_refs, px, b'#'),
        pixel_rects_from_rows(&dark_refs, px, b'#'),
    )
}

pub fn sun_calc_minutes(lat: f64, lon: f64) -> (f64, f64) {
    let now = Local::now();
    let doy = now.ordinal() as f64;
    let gm = 2.0 * std::f64::consts::PI / 365.0 * (doy - 0.5);
    let eq = 229.18
        * (0.000075 + 0.001868 * gm.cos()
            - 0.032077 * gm.sin()
            - 0.014615 * (2.0 * gm).cos()
            - 0.040849 * (2.0 * gm).sin());
    let dec = 0.006918 - 0.399912 * gm.cos() + 0.070257 * gm.sin() - 0.006758 * (2.0 * gm).cos()
        + 0.000907 * (2.0 * gm).sin()
        - 0.002697 * (3.0 * gm).cos()
        + 0.00148 * (3.0 * gm).sin();
    let la = lat.to_radians();
    let c = ((90.833f64.to_radians().cos()) / (la.cos() * dec.cos()) - la.tan() * dec.tan())
        .clamp(-0.999, 0.999);
    let ha = c.acos().to_degrees();
    let tz = now.offset().local_minus_utc() as f64 / 60.0;
    let sr = ((720.0 - 4.0 * (lon + ha) - eq + tz) % 1440.0 + 1440.0) % 1440.0;
    let ss = ((720.0 - 4.0 * (lon - ha) - eq + tz) % 1440.0 + 1440.0) % 1440.0;
    (sr, ss)
}

fn mix_color(a: Color, b: Color, k: f32) -> Color {
    let k = k.clamp(0.0, 1.0);
    Color::argb(
        (a.a as f32 + (b.a as f32 - a.a as f32) * k).round() as u8,
        (a.r as f32 + (b.r as f32 - a.r as f32) * k).round() as u8,
        (a.g as f32 + (b.g as f32 - a.g as f32) * k).round() as u8,
        (a.b as f32 + (b.b as f32 - a.b as f32) * k).round() as u8,
    )
}

fn dim_color(c: Color, g: f32) -> Color {
    let l = 0.3 * c.r as f32 + 0.59 * c.g as f32 + 0.11 * c.b as f32;
    let f = 1.0 - 0.3 * g;
    Color::argb(
        c.a,
        (((c.r as f32 + (l - c.r as f32) * g) * f).clamp(0.0, 255.0)) as u8,
        (((c.g as f32 + (l - c.g as f32) * g) * f).clamp(0.0, 255.0)) as u8,
        (((c.b as f32 + (l - c.b as f32) * g) * f).clamp(0.0, 255.0)) as u8,
    )
}

#[derive(Clone, Debug, Default)]
pub struct SkyDrawItem {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: Color,
}

#[derive(Clone, Debug, Default)]
pub struct SkyFrameOutput {
    pub grad_top: Color,
    pub grad_bot: Color,
    pub rects: Vec<SkyDrawItem>,
    pub sun_glow: Option<(f32, f32, f32, Color)>, // cx, cy, r, col
    pub tooltip: String,
    pub backdrop_items: Vec<SkyDrawItem>,
    /// An animated theme's layers (behind the card, the sky row, above the content)
    pub scene: Option<crate::scenes::SceneFrame>,
}

#[derive(Default)]
struct SharedWeatherState {
    place: Option<WeatherPlace>,
    wx: Option<WeatherData>,
    use_met_no: bool,
    busy: bool,
    last_geo_try: Option<Instant>,
    last_wx_try: Option<Instant>,
}

#[derive(Clone)]
struct CloudParticle {
    shape_idx: usize,
    w: f32,
    x: f32,
    fy: f32,
    v: f32,
    fade: f32,
}

#[derive(Clone)]
struct DropParticle {
    x: f32,
    y: f32,
    v: f32,
}

#[derive(Clone)]
struct FlakeParticle {
    x: f32,
    y: f32,
    v: f32,
    ph: f32,
}

pub struct SkyEngine {
    pub force_phase: Option<String>,
    pub force_wx: Option<i32>,
    tick: u64,
    flash: usize,
    rng: u64,
    stars: Vec<(f32, f32)>,
    clouds: Vec<CloudParticle>,
    fog_x: [f32; 3],
    drops: Vec<DropParticle>,
    flakes: Vec<FlakeParticle>,
    shared: Arc<Mutex<SharedWeatherState>>,
    scenes: crate::scenes::SceneEngine,
    /// Where the sky row sits on the card, and whether Clawd sleeps: set before each step
    pub scene_sky_y: f32,
    pub scene_asleep: bool,
}

impl SkyEngine {
    pub fn new() -> Self {
        let mut s = Self {
            force_phase: None,
            force_wx: None,
            tick: 0,
            flash: 0,
            rng: 0x517C_C1B7_2722_0A95,
            stars: Vec::with_capacity(20),
            clouds: Vec::with_capacity(9),
            fog_x: [0.1, 0.55, 0.95],
            drops: vec![DropParticle { x: 0.0, y: -99.0, v: 0.0 }; 40],
            flakes: vec![FlakeParticle { x: 0.0, y: -99.0, v: 0.0, ph: 0.0 }; 34],
            shared: Arc::new(Mutex::new(SharedWeatherState::default())),
            scenes: crate::scenes::SceneEngine::new(),
            scene_sky_y: 60.0,
            scene_asleep: false,
        };
        for _ in 0..20 {
            let fx = s.next_f32();
            let fy = s.next_f32() * 0.6;
            s.stars.push((fx, fy));
        }
        let widths = [24.0f32, 16.0, 20.0];
        for i in 0..9 {
            let fy = 0.05 + 0.3 * s.next_f32();
            let v = 0.7 + 0.6 * s.next_f32();
            let x = s.next_f32() * 240.0;
            s.clouds.push(CloudParticle {
                shape_idx: i % 3,
                w: widths[i % 3],
                x,
                fy,
                v,
                fade: 0.0,
            });
        }
        s
    }

    fn next_f32(&mut self) -> f32 {
        self.rng = self
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1);
        ((self.rng >> 32) as u32 as f64 / (u32::MAX as f64 + 1.0)) as f32
    }

    pub fn force_secret(&mut self, id: &str) {
        self.scenes.force_secret(id);
    }

    pub fn set_preview(&mut self, phase: Option<&str>, wx: Option<i32>) {
        self.force_phase = phase.filter(|s| !s.is_empty()).map(|s| s.to_string());
        self.force_wx = wx;
    }

    pub fn maybe_poll_weather(&self, cfg: &Config, online_enabled: bool) {
        if !online_enabled || !cfg.show_sky {
            return;
        }
        let mut st = match self.shared.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if st.busy {
            return;
        }

        let cfg_coords = match (cfg.weather_lat.parse::<f64>(), cfg.weather_lon.parse::<f64>()) {
            (Ok(lat), Ok(lon)) => Some(WeatherPlace { lat, lon, city: None }),
            _ => None,
        };
        if let Some(p) = cfg_coords {
            st.place = Some(p);
        }

        let now = Instant::now();
        if st.place.is_none() {
            if let Some(prev) = st.last_geo_try {
                if now.duration_since(prev) < Duration::from_secs(600) {
                    return;
                }
            }
            st.last_geo_try = Some(now);
            st.busy = true;
            let lang = cfg.language.clone();
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let url = format!("https://ipwho.is/?lang={}", lang);
                let agent = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(8))
                    .user_agent("clawd-usage-winwidget")
                    .build();
                if let Ok(resp) = agent.get(&url).call() {
                    if let Ok(text) = resp.into_string() {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                            if v.get("success").and_then(|b| b.as_bool()) != Some(false) {
                                if let (Some(lat), Some(lon)) = (
                                    v.get("latitude").and_then(|x| x.as_f64()),
                                    v.get("longitude").and_then(|x| x.as_f64()),
                                ) {
                                    let city = v.get("city").and_then(|x| x.as_str()).map(|s| s.to_string());
                                    if let Ok(mut g) = shared.lock() {
                                        g.place = Some(WeatherPlace { lat, lon, city });
                                        g.last_wx_try = None;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Ok(mut g) = shared.lock() {
                    g.busy = false;
                }
            });
            return;
        }

        let every = Duration::from_secs(cfg.weather_interval_seconds.max(300.0) as u64);
        if let Some(prev) = st.last_wx_try {
            if now.duration_since(prev) < every {
                return;
            }
        }
        let Some(place) = st.place.clone() else { return };
        let use_alt = st.use_met_no;
        st.last_wx_try = Some(now);
        st.busy = true;
        let shared = Arc::clone(&self.shared);

        thread::spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(10))
                .user_agent("clawd-usage-winwidget")
                .build();
            let url = if use_alt {
                format!(
                    "https://api.met.no/weatherapi/locationforecast/2.0/compact?lat={:.4}&lon={:.4}",
                    place.lat, place.lon
                )
            } else {
                format!(
                    "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current=weather_code,temperature_2m,wind_speed_10m&daily=sunrise,sunset&timezone=auto&forecast_days=1",
                    place.lat, place.lon
                )
            };

            let parsed = agent
                .get(&url)
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());

            if let Ok(mut g) = shared.lock() {
                if use_alt {
                    if let Some(j) = parsed {
                        if let Some(wx) = parse_met_no(&j) {
                            g.wx = Some(wx);
                        }
                    }
                } else if let Some(j) = parsed.as_ref().filter(|v| v.get("current").is_some()) {
                    let cur = &j["current"];
                    let code = cur.get("weather_code").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                    let temp = cur.get("temperature_2m").and_then(|v| v.as_f64()).unwrap_or(18.0);
                    let wind = cur.get("wind_speed_10m").and_then(|v| v.as_f64()).unwrap_or(8.0);
                    let sr = j
                        .pointer("/daily/sunrise/0")
                        .and_then(|v| v.as_str())
                        .and_then(parse_hhmm_after_t);
                    let ss = j
                        .pointer("/daily/sunset/0")
                        .and_then(|v| v.as_str())
                        .and_then(parse_hhmm_after_t);
                    g.wx = Some(WeatherData {
                        code,
                        temp_c: temp,
                        wind_kmh: wind,
                        sunrise_min: sr,
                        sunset_min: ss,
                        fetched_at: Instant::now(),
                    });
                } else {
                    g.use_met_no = true;
                    g.last_wx_try = None;
                }
                g.busy = false;
            }
        });
    }

    pub fn card_sky_mode(&self, cfg: &Config, app_id: &str) -> String {
        let th = effective_theme_id(cfg);
        let scene = match th.as_str() {
            "halloween" => "halloween",
            "christmas" => "christmas",
            "cyberpunk" => "cyberpunk",
            "space" => "space",
            "ocean" => "ocean",
            _ => "",
        };
        if !scene.is_empty() {
            return format!("scene:{}", scene);
        }
        let app_scene = cfg.app(app_id).scene.to_ascii_lowercase();
        if app_scene == "real" {
            return "real".to_string();
        }
        if !app_scene.is_empty() && app_scene != "auto" {
            return format!("app:{}", app_scene);
        }
        if cfg.sky_mode.eq_ignore_ascii_case("app") {
            let def = match app_id {
                "codex" => "matrix",
                "antigravity" => "nebula",
                "openchamber" => "forge",
                _ => "starry",
            };
            return format!("app:{}", def);
        }
        "real".to_string()
    }

    pub fn step(&mut self, cfg: &Config, app_id: &str, sky_w: f32, sky_h: f32, card_w: f32, card_h: f32) -> SkyFrameOutput {
        self.tick = self.tick.wrapping_add(1);
        let mode = self.card_sky_mode(cfg, app_id);
        if let Some(scene_id) = mode.strip_prefix("scene:") {
            return self.step_theme_scene(scene_id, sky_w, sky_h, card_w, card_h, &cfg.language);
        }
        if let Some(app_sc) = mode.strip_prefix("app:") {
            return self.step_app_sky(app_sc, sky_w, sky_h);
        }
        self.step_real_sky(sky_w, sky_h)
    }

    fn step_app_sky(&mut self, scene_id: &str, w: f32, h: f32) -> SkyFrameOutput {
        let (grad_top, grad_bot) = match scene_id {
            "matrix" => (Color::argb(0x00, 0x06, 0x4E, 0x3B), Color::argb(0x30, 0x10, 0xB9, 0x81)),
            "nebula" => (Color::argb(0x00, 0x31, 0x2E, 0x81), Color::argb(0x3D, 0x7C, 0x3A, 0xED)),
            "forge" => (Color::argb(0x00, 0x78, 0x35, 0x0F), Color::argb(0x38, 0xD9, 0x77, 0x06)),
            "ocean" => (Color::argb(0x00, 0x0C, 0x4A, 0x6E), Color::argb(0x38, 0x06, 0xB6, 0xD4)),
            "cyberpunk" => (Color::argb(0x00, 0x1E, 0x1B, 0x4B), Color::argb(0x38, 0x00, 0xE5, 0xFF)),
            _ => (Color::argb(0x00, 0x30, 0x4A, 0x8C), Color::argb(0x33, 0x30, 0x4A, 0x8C)),
        };
        let mut rects = Vec::new();
        let t = self.tick as f32;

        match scene_id {
            "starry" => {
                for (i, &(fx, fy)) in self.stars.iter().take(18).enumerate() {
                    let op = 0.25 + 0.6 * ((t + (i * 5) as f32) / 14.0).sin().abs();
                    rects.push(SkyDrawItem {
                        x: fx * w,
                        y: (0.08 + fy) * h,
                        w: 1.4,
                        h: 1.4,
                        color: Color::rgb(0xF8, 0xFA, 0xFC).with_alpha((op * 255.0) as u8),
                    });
                }
                let moon_dark = pixel_rects_from_rows(
                    &["..###..", ".#####.", "#######", "#######", ".#####.", "..###.."],
                    1.35,
                    b'#',
                );
                for r in moon_dark {
                    rects.push(SkyDrawItem {
                        x: 102.0 + r.x,
                        y: 7.0 + r.y,
                        w: r.w,
                        h: r.h,
                        color: Color::argb(0x2E, 0xE5, 0xE7, 0xEB),
                    });
                }
                let moon_lit = pixel_rects_from_rows(
                    &["...##..", "...###.", "...####", "...####", "...###.", "...##.."],
                    1.35,
                    b'#',
                );
                for r in moon_lit {
                    rects.push(SkyDrawItem {
                        x: 102.0 + r.x,
                        y: 7.0 + r.y,
                        w: r.w,
                        h: r.h,
                        color: Color::rgb(0xF1, 0xF5, 0xF9),
                    });
                }
            }
            "matrix" => {
                for i in 0..14 {
                    let fx = 0.04 + (i as f32 / 14.5) * 0.92;
                    let spd = 0.9 + (i % 4) as f32 * 0.35;
                    let y = ((i as f32 * 7.0) + t * spd) % h.max(1.0);
                    let col = if i % 3 == 0 {
                        Color::argb(0x80, 0xA7, 0xF3, 0xD0)
                    } else {
                        Color::argb(0x55, 0x34, 0xD3, 0x99)
                    };
                    rects.push(SkyDrawItem {
                        x: fx * w,
                        y,
                        w: 1.5,
                        h: if i % 2 == 1 { 3.5 } else { 2.0 },
                        color: col,
                    });
                }
            }
            "nebula" => {
                for i in 0..14 {
                    let fx = 0.05 + (i as f32 / 14.5) * 0.9;
                    let spd = 0.65 + (i % 3) as f32 * 0.25;
                    let y = h - (((i as f32 * 9.0) + t * spd) % (h + 2.0));
                    let sway = 2.0 * (t / 6.0 + i as f32).sin();
                    let col = if i % 2 == 1 {
                        Color::argb(0x90, 0xC4, 0xB5, 0xFD)
                    } else {
                        Color::argb(0x75, 0xF4, 0x72, 0xB6)
                    };
                    rects.push(SkyDrawItem {
                        x: fx * w + sway,
                        y,
                        w: 1.6,
                        h: 1.6,
                        color: col,
                    });
                }
                rects.push(SkyDrawItem {
                    x: 106.0,
                    y: 10.0,
                    w: 6.0,
                    h: 6.0,
                    color: Color::argb(0x88, 0x81, 0x8C, 0xF8),
                });
                rects.push(SkyDrawItem {
                    x: 102.5,
                    y: 12.2,
                    w: 13.0,
                    h: 1.6,
                    color: Color::argb(0xAA, 0xF4, 0x72, 0xB6),
                });
            }
            _ => {
                let (c1, c2) = match scene_id {
                    "ocean" => (Color::argb(0x70, 0x7D, 0xD3, 0xFC), Color::argb(0x50, 0xE0, 0xF2, 0xFE)),
                    "cyberpunk" => (Color::argb(0x80, 0x00, 0xE5, 0xFF), Color::argb(0x70, 0xF4, 0x72, 0xB6)),
                    _ => (Color::argb(0x88, 0xFB, 0xBF, 0x24), Color::argb(0x66, 0xFB, 0x92, 0x3C)),
                };
                for i in 0..13 {
                    let fx = 0.05 + (i as f32 / 13.5) * 0.9;
                    let spd = 0.85 + (i % 3) as f32 * 0.3;
                    let y = h - (((i as f32 * 8.0) + t * spd) % (h + 2.0));
                    let sway = 2.0 * (t / 6.0 + i as f32).sin();
                    rects.push(SkyDrawItem {
                        x: fx * w + sway,
                        y,
                        w: 1.8,
                        h: 1.8,
                        color: if i % 2 == 1 { c1 } else { c2 },
                    });
                }
            }
        }

        SkyFrameOutput {
            grad_top,
            grad_bot,
            rects,
            sun_glow: None,
            tooltip: String::new(),
            backdrop_items: Vec::new(),
            scene: None,
        }
    }

    fn step_theme_scene(&mut self, scene_id: &str, sky_w: f32, sky_h: f32, card_w: f32, card_h: f32, lang: &str) -> SkyFrameOutput {
        // Christmas keeps a starry night behind its row; the others bring their own sky
        let mut out = if scene_id == "christmas" {
            self.step_app_sky("starry", sky_w, sky_h)
        } else {
            SkyFrameOutput::default()
        };
        let (top, bot) = match scene_id {
            "halloween" => (Color::argb(0x18, 0x3B, 0x17, 0x47), Color::argb(0x40, 0xF9, 0x73, 0x16)),
            "christmas" => (Color::argb(0x10, 0x0F, 0x17, 0x2A), Color::argb(0x38, 0x1E, 0x3A, 0x8A)),
            "cyberpunk" => (Color::argb(0x00, 0x1E, 0x1B, 0x4B), Color::argb(0x38, 0xFF, 0x2A, 0x6D)),
            "space" => (Color::argb(0x00, 0x31, 0x2E, 0x81), Color::argb(0x3D, 0x7C, 0x3A, 0xED)),
            _ => (Color::argb(0x00, 0x0C, 0x4A, 0x6E), Color::argb(0x38, 0x06, 0xB6, 0xD4)),
        };
        out.grad_top = top;
        out.grad_bot = bot;
        let (sy, asleep) = (self.scene_sky_y, self.scene_asleep);
        out.scene = Some(self.scenes.step(scene_id, self.tick as i64, sky_w, sky_h, card_w, card_h, sy, asleep, lang));
        out
    }

    fn step_real_sky(&mut self, w: f32, h: f32) -> SkyFrameOutput {
        let (place, live_wx) = {
            let g = self.shared.lock().ok();
            let pl = g.as_ref().and_then(|s| s.place.clone());
            let wx = g
                .as_ref()
                .and_then(|s| s.wx.clone())
                .filter(|w| w.fetched_at.elapsed() < Duration::from_secs(3 * 3600));
            (pl, wx)
        };

        let (sr, ss) = if let (Some(r), Some(s)) = (
            live_wx.as_ref().and_then(|w| w.sunrise_min),
            live_wx.as_ref().and_then(|w| w.sunset_min),
        ) {
            (r, s)
        } else if let Some(ref p) = place {
            sun_calc_minutes(p.lat, p.lon)
        } else {
            (420.0, 1140.0)
        };

        let now = Local::now();
        let mut t = now.hour() as f64 * 60.0 + now.minute() as f64 + now.second() as f64 / 60.0;
        if let Some(ref ph) = self.force_phase {
            match ph.as_str() {
                "dawn" => t = sr - 10.0,
                "day" => t = (sr + ss) / 2.0,
                "dusk" => t = ss + 10.0,
                "night" => t = 0.0,
                _ => {}
            }
        }

        let (code, wind, temp_opt) = if let Some(fw) = self.force_wx {
            (fw, 12.0f32, None)
        } else if let Some(ref wx) = live_wx {
            (wx.code, wx.wind_kmh as f32, Some(wx.temp_c))
        } else {
            (0, 8.0f32, None)
        };

        let kind = weather_kind(code);

        let night = (Color::argb(0x00, 0x30, 0x4A, 0x8C), Color::argb(0x1A, 0x30, 0x4A, 0x8C), 0.0f32);
        let dawn = (Color::argb(0x00, 0x40, 0x4E, 0x8A), Color::argb(0x33, 0xE0, 0x8A, 0x66), 0.5f32);
        let day = (Color::argb(0x00, 0x4A, 0x8C, 0xCB), Color::argb(0x2E, 0x6F, 0xA8, 0xD8), 1.0f32);
        let dusk = (Color::argb(0x00, 0x38, 0x30, 0x70), Color::argb(0x33, 0xD8, 0x6A, 0x50), 0.5f32);

        let stops = [
            (sr - 80.0, night),
            (sr - 10.0, dawn),
            (sr + 70.0, day),
            (ss - 70.0, day),
            (ss + 10.0, dusk),
            (ss + 80.0, night),
        ];
        let mut pal_a = night;
        let mut pal_b = night;
        let mut k = 0.0f32;
        for i in 0..(stops.len() - 1) {
            if t >= stops[i].0 && t < stops[i + 1].0 {
                pal_a = stops[i].1;
                pal_b = stops[i + 1].1;
                k = ((t - stops[i].0) / (stops[i + 1].0 - stops[i].0).max(1.0)) as f32;
                break;
            }
        }
        let light = pal_a.2 + (pal_b.2 - pal_a.2) * k;
        let g = kind.cover * 0.9;
        let grad_top = dim_color(mix_color(pal_a.0, pal_b.0, k), g);
        let grad_bot = dim_color(mix_color(pal_a.1, pal_b.1, k), g);

        let mut rects = Vec::new();
        let mut sun_glow = None;

        // Stars
        let star_op = ((1.0 - light * 2.0) * (1.0 - kind.cover * 1.4).max(0.0)).max(0.0);
        if star_op > 0.01 {
            for (i, &(fx, fy)) in self.stars.iter().enumerate() {
                let op = star_op * (0.55 + 0.45 * (self.tick as f32 / 7.0 + i as f32 * 1.7).sin());
                rects.push(SkyDrawItem {
                    x: (fx * (w - 2.0)).round(),
                    y: (2.0 + fy * h).round(),
                    w: 1.2,
                    h: 1.2,
                    color: Color::rgb(0xF8, 0xFA, 0xFC).with_alpha((op.clamp(0.0, 1.0) * 180.0) as u8),
                });
            }
        }

        // Sun & Moon along arc
        let vis = (1.0 - kind.cover * 1.15).max(0.0);
        let p_sun = (t - sr) / (ss - sr).max(1.0);
        if (-0.06..=1.06).contains(&p_sun) && vis > 0.01 {
            let alt = (std::f64::consts::PI * p_sun).sin() as f32;
            let cx = 7.0 + p_sun as f32 * (w - 14.0);
            let cy = h + 3.0 - alt * (h - 12.0);
            let sun_col = mix_color(
                Color::rgb(0xFB, 0x92, 0x3C),
                Color::rgb(0xFD, 0xE6, 0x8A),
                (alt * 1.6).clamp(0.0, 1.0),
            )
            .with_alpha((vis * 210.0) as u8);
            sun_glow = Some((cx, cy, 10.0, Color::rgb(0xFD, 0xE6, 0x8A).with_alpha((vis * 64.0) as u8)));
            let sun_px = pixel_rects_from_rows(
                &["..###..", ".#####.", "#######", "#######", "#######", ".#####.", "..###.."],
                1.4,
                b'#',
            );
            for r in sun_px {
                rects.push(SkyDrawItem {
                    x: cx - 4.9 + r.x,
                    y: cy - 4.9 + r.y,
                    w: r.w,
                    h: r.h,
                    color: sun_col,
                });
            }
        }

        let q_moon = ((t - ss + 1440.0) % 1440.0) / (sr + 1440.0 - ss).max(1.0);
        if (-0.06..=1.06).contains(&q_moon) && vis > 0.01 {
            let alt = (std::f64::consts::PI * q_moon).sin() as f32;
            let cx = 7.0 + q_moon as f32 * (w - 14.0) - 4.55;
            let cy = h + 3.0 - alt * (h - 12.0) - 4.55;
            let lat = place.as_ref().map(|p| p.lat).unwrap_or(50.0);
            let (lit_px, dark_px) = moon_phase_sprites(lat, 1.3);
            for r in dark_px {
                rects.push(SkyDrawItem {
                    x: cx + r.x,
                    y: cy + r.y,
                    w: r.w,
                    h: r.h,
                    color: Color::rgb(0xE5, 0xE7, 0xEB).with_alpha((vis * 46.0) as u8),
                });
            }
            for r in lit_px {
                rects.push(SkyDrawItem {
                    x: cx + r.x,
                    y: cy + r.y,
                    w: r.w,
                    h: r.h,
                    color: Color::rgb(0xF1, 0xF5, 0xF9).with_alpha((vis * 215.0) as u8),
                });
            }
        }

        let dens = (w / 140.0).max(1.0);
        let want_clouds = ((kind.cover * 5.0 * dens).round() as usize).min(self.clouds.len());
        let want_rain = ((kind.rain as f32 * dens).round() as usize).min(self.drops.len());
        let want_snow = ((kind.snow as f32 * dens).round() as usize).min(self.flakes.len());

        let mut cloud_col = mix_color(Color::rgb(0x5E, 0x5E, 0x68), Color::rgb(0xB4, 0xB4, 0xBC), light);
        if kind.rain > 0 || kind.storm {
            cloud_col = mix_color(cloud_col, Color::rgb(0x52, 0x52, 0x5B), 0.55);
        }
        let cloud_shapes: [&[&str]; 3] = [
            &["....###.....", "..#######...", ".##########.", "############"],
            &["..###...", ".######.", "########"],
            &["...##.##..", ".########.", "##########"],
        ];

        let drift = 0.04 + wind / 350.0;
        let mut clouds = std::mem::take(&mut self.clouds);
        for (i, c) in clouds.iter_mut().enumerate() {
            let target = if i < want_clouds { 1.0 } else { 0.0 };
            c.fade += (target - c.fade).clamp(-0.03, 0.03);
            if c.fade <= 0.01 {
                continue;
            }
            c.x += drift * c.v;
            if c.x > w {
                c.x = -c.w;
                c.fy = 0.05 + 0.3 * self.next_f32();
            }
            let alpha = (0.65 * c.fade * 190.0) as u8;
            let col = cloud_col.with_alpha(alpha);
            for r in pixel_rects_from_rows(cloud_shapes[c.shape_idx], 2.0, b'#') {
                rects.push(SkyDrawItem {
                    x: c.x.round() + r.x,
                    y: (c.fy * h).round() + r.y,
                    w: r.w,
                    h: r.h,
                    color: col,
                });
            }
        }
        self.clouds = clouds;

        // Fog
        if kind.fog {
            for (i, fx) in self.fog_x.iter_mut().enumerate() {
                *fx = (*fx + 0.0015) % 1.6;
                let fy = 0.42 + 0.2 * i as f32;
                let op = 0.14 + 0.05 * (self.tick as f32 / 20.0 + fy * 10.0).sin();
                rects.push(SkyDrawItem {
                    x: (*fx - 0.6) * w,
                    y: fy * h,
                    w: w * 0.6,
                    h: 3.0,
                    color: Color::rgb(0xE5, 0xE7, 0xEB).with_alpha((op * 255.0) as u8),
                });
            }
        }

        // Rain
        let slant = (wind / 25.0).min(1.2);
        let mut drops = std::mem::take(&mut self.drops);
        for (i, d) in drops.iter_mut().enumerate() {
            if i >= want_rain {
                d.y = -99.0;
                continue;
            }
            if d.y < -50.0 || d.y > h {
                d.x = self.next_f32() * (w + 10.0) - 10.0;
                d.y = if d.y < -50.0 { self.next_f32() * h } else { -4.0 };
                d.v = 3.5 + 1.5 * self.next_f32();
            }
            d.y += d.v;
            d.x += slant;
            rects.push(SkyDrawItem {
                x: d.x,
                y: d.y,
                w: 1.0,
                h: 3.5,
                color: Color::argb(0x80, 0x93, 0xC5, 0xFD),
            });
        }
        self.drops = drops;

        // Snow
        let mut flakes = std::mem::take(&mut self.flakes);
        for (i, f) in flakes.iter_mut().enumerate() {
            if i >= want_snow {
                f.y = -99.0;
                continue;
            }
            if f.y < -50.0 || f.y > h {
                f.x = self.next_f32() * w;
                f.y = if f.y < -50.0 { self.next_f32() * h } else { -2.0 };
                f.v = 0.3 + 0.35 * self.next_f32();
                f.ph = self.next_f32() * std::f32::consts::TAU;
            }
            f.y += f.v;
            rects.push(SkyDrawItem {
                x: f.x + 1.5 * (self.tick as f32 / 9.0 + f.ph).sin() + slant * f.y / 4.0,
                y: f.y,
                w: 1.6,
                h: 1.6,
                color: Color::argb(0xC0, 0xE4, 0xE4, 0xE7),
            });
        }
        self.flakes = flakes;

        if kind.snow > 0 {
            let snow_col = mix_color(
                Color::argb(0x50, 0xA1, 0xA8, 0xB5),
                Color::argb(0x80, 0xDD, 0xE4, 0xEC),
                light,
            );
            rects.push(SkyDrawItem {
                x: 0.0,
                y: h - 1.5,
                w,
                h: 1.5,
                color: snow_col,
            });
        }

        // Thunderstorm lightning flash
        if kind.storm && self.flash == 0 && (self.next_f32() * 140.0) < 1.0 {
            self.flash = 7;
        }
        if self.flash > 0 {
            let flash_ops = [0.0f32, 0.18, 0.05, 0.0, 0.25, 0.1, 0.04];
            let op = flash_ops[self.flash - 1];
            self.flash -= 1;
            if op > 0.0 {
                rects.push(SkyDrawItem {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                    color: Color::rgb(0xF8, 0xFA, 0xFC).with_alpha((op * 255.0) as u8),
                });
            }
        }

        // Build tooltip
        let mut tip_lines = Vec::new();
        if self.force_phase.is_some() || self.force_wx.is_some() {
            let mut what = Vec::new();
            if let Some(ref p) = self.force_phase {
                what.push(p.clone());
            }
            if self.force_wx.is_some() {
                what.push(kind.name.to_string());
            }
            tip_lines.push(format!("dev · {}", what.join(", ")));
        } else if let Some(temp) = temp_opt {
            let t_round = temp.round() as i32;
            let sign = if t_round > 0 { "+" } else { "" };
            let mut line = format!("{}{}°, {}", sign, t_round, kind.name);
            if let Some(city) = place.as_ref().and_then(|p| p.city.as_deref()).filter(|c| !c.is_empty()) {
                line = format!("{} · {}", city, line);
            }
            tip_lines.push(line);
            tip_lines.push(format!("Wind: {} m/s", (wind / 3.6).round() as i32));
        } else {
            tip_lines.push("Live sky (fetching weather...)".to_string());
        }
        let fmt_hm = |m: f64| {
            let tot = m.round().rem_euclid(1440.0) as i32;
            format!("{:02}:{:02}", tot / 60, tot % 60)
        };
        tip_lines.push(format!("Sun: {} – {}", fmt_hm(sr), fmt_hm(ss)));
        let (mname, mlit) = moon_info();
        tip_lines.push(format!("Moon: {} ({}% lit)", mname, mlit));

        SkyFrameOutput {
            grad_top,
            grad_bot,
            rects,
            sun_glow,
            tooltip: tip_lines.join("\n"),
            backdrop_items: Vec::new(),
            scene: None,
        }
    }
}

fn parse_hhmm_after_t(iso: &str) -> Option<f64> {
    let (_, time_part) = iso.split_once('T')?;
    let mut parts = time_part.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    Some(h * 60.0 + m)
}

fn parse_met_no(j: &serde_json::Value) -> Option<WeatherData> {
    let data = j.pointer("/properties/timeseries/0/data")?;
    let raw_sym = data
        .pointer("/next_1_hours/summary/symbol_code")
        .and_then(|v| v.as_str())
        .unwrap_or("cloudy");
    let sym = raw_sym
        .trim_end_matches("_day")
        .trim_end_matches("_night")
        .trim_end_matches("_polartwilight");
    let lvl = if sym.starts_with("light") {
        0
    } else if sym.starts_with("heavy") {
        2
    } else {
        1
    };
    let shw = sym.contains("showers");
    let code = if sym.contains("thunder") {
        95
    } else if sym.contains("snow") {
        if shw {
            [85, 85, 86][lvl]
        } else {
            [71, 73, 75][lvl]
        }
    } else if sym.contains("sleet") {
        if lvl == 2 { 67 } else { 66 }
    } else if sym.contains("rain") {
        if shw {
            [80, 81, 82][lvl]
        } else {
            [61, 63, 65][lvl]
        }
    } else if sym.starts_with("fog") {
        45
    } else if sym.starts_with("cloudy") {
        3
    } else if sym.starts_with("partlycloudy") {
        2
    } else if sym.starts_with("fair") {
        1
    } else if sym.starts_with("clearsky") {
        0
    } else {
        3
    };

    let temp = data
        .pointer("/instant/details/air_temperature")
        .and_then(|v| v.as_f64())
        .unwrap_or(18.0);
    let wind_ms = data
        .pointer("/instant/details/wind_speed")
        .and_then(|v| v.as_f64())
        .unwrap_or(2.2);

    Some(WeatherData {
        code,
        temp_c: temp,
        wind_kmh: wind_ms * 3.6,
        sunrise_min: None,
        sunset_min: None,
        fetched_at: Instant::now(),
    })
}
