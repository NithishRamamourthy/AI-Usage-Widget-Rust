// Renders and animates all 4 selectable Taskbar Pill styles:
//   - 'terrarium'   (#5, default): Bounded per-app mini terrariums — each pet stays inside its own clipped lane!
//   - 'mascot-bars' (#1):          Frosted capsule with live mini pixel mascots + stacked dual bars
//   - 'rings'       (#3):          Frosted capsule with concentric dual-limit progress rings
//   - 'capsules'    (#4):          Separate per-app frosted glow capsules (no outer box)

use std::collections::HashMap;
use std::path::Path;

use crate::config::Config;
use crate::i18n::{tr, tr_fmt};
use crate::mascot::{render_mascot_frame, MascotFrame, MINI_PX, MINI_PY};
use crate::providers::ProviderSnapshot;
use crate::render::{Canvas, D2DEngine, FontWeightKind, RectF, TextAlign};
use crate::skins::active_skin;
use crate::theme::{level_color, parse_hex_or, Color};

#[derive(Clone, Debug)]
struct WalkerState {
    x: f32,
    dir: i32,
    blink_at: u64,
}

pub struct PillUiState {
    pub tick: u64,
    walkers: HashMap<String, WalkerState>,
}

impl PillUiState {
    pub fn new() -> Self {
        Self {
            tick: 0,
            walkers: HashMap::new(),
        }
    }

    pub fn step_walkers(&mut self, active_list: &[&ProviderSnapshot], mascots_rest_when_idle: bool) {
        self.tick = self.tick.wrapping_add(1);
        let t = self.tick;
        for (i, s) in active_list.iter().enumerate() {
            let w = self.walkers.entry(s.id.clone()).or_insert_with(|| WalkerState {
                x: 8.0 + ((i * 9) % 20) as f32,
                dir: if i % 2 == 0 { 1 } else { -1 },
                blink_at: 20 + i as u64 * 11,
            });
            let busy = s.busy > 0 || s.waiting > 0;
            let still = mascots_rest_when_idle && !busy;
            if t > w.blink_at + 1 {
                w.blink_at = t + 26 + (t % 29);
            }
            if !still {
                let spd = if busy { 0.85 } else { 0.35 };
                w.x += spd * w.dir as f32;
                if w.x >= 28.0 {
                    w.x = 28.0;
                    w.dir = -1;
                } else if w.x <= 3.0 {
                    w.x = 3.0;
                    w.dir = 1;
                }
            }
        }
    }

    /// Computes `(dip_w, dip_h)` of the pill window before drawing. Returns `None` if hidden.
    pub fn measure(
        &self,
        engine: &mut D2DEngine,
        cfg: &Config,
        active_list: &[&ProviderSnapshot],
    ) -> Option<(f32, f32)> {
        if !cfg.show_pill {
            return None;
        }
        if active_list.is_empty() {
            if cfg.idle_behavior.eq_ignore_ascii_case("hide") {
                return None;
            }
            let lbl = tr(&cfg.language, "AI Idle");
            let (tw, _) = engine.measure_text(lbl, false, 10.5, FontWeightKind::SemiBold, 300.0, false);
            return Some(((16.0 + 11.0 + tw).ceil(), 26.0));
        }

        let style = normalized_style(&cfg.pill_style);
        match style {
            "terrarium" => {
                let mut w = 6.0f32;
                for (i, s) in active_list.iter().enumerate() {
                    if i > 0 {
                        w += 5.0;
                    }
                    let has_sec = cfg.pill_show_weekly && s.pct_week.is_some() && s.pct_5h.is_some();
                    w += if has_sec { 102.0 } else { 88.0 };
                }
                Some((w.ceil(), 31.0))
            }
            "mascot-bars" => {
                let mut w = 18.0f32;
                for (i, s) in active_list.iter().enumerate() {
                    if i > 0 {
                        w += 13.0;
                    }
                    let (prim, sec_opt) = pill_texts(cfg, s);
                    let (tw1, _) = engine.measure_text(&prim, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|t| engine.measure_text(t, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 1.0)
                        .unwrap_or(0.0);
                    w += 9.0 + 25.0 + 29.0 + tw1 + tw2;
                }
                Some((w.ceil(), 30.0))
            }
            "rings" => {
                let mut w = 16.0f32;
                for (i, s) in active_list.iter().enumerate() {
                    if i > 0 {
                        w += 11.0;
                    }
                    let (prim, sec_opt) = pill_texts(cfg, s);
                    let (tw1, _) = engine.measure_text(&prim, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|t| engine.measure_text(t, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 1.0)
                        .unwrap_or(0.0);
                    w += 10.0 + 29.0 + tw1 + tw2;
                }
                Some((w.ceil(), 32.0))
            }
            _ => {
                let mut w = 0.0f32;
                for (i, s) in active_list.iter().enumerate() {
                    if i > 0 {
                        w += 5.0;
                    }
                    let (prim, sec_opt) = pill_capsule_texts(cfg, s);
                    let (cw, _) = engine.measure_text(&s.short, false, 10.5, FontWeightKind::Bold, 80.0, false);
                    let (tw1, _) = engine.measure_text(&prim, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|t| engine.measure_text(t, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 2.0)
                        .unwrap_or(0.0);
                    w += 18.0 + 11.0 + cw + 4.0 + tw1 + tw2;
                }
                Some((w.ceil(), 28.0))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        cv: &mut Canvas<'_>,
        cfg: &Config,
        root_dir: &Path,
        active_list: &[&ProviderSnapshot],
        focused_app: &str,
        flyout_open: bool,
        hover_mouse: Option<(f32, f32)>,
    ) {
        let lang = &cfg.language;
        let dip_w = cv.dip_w;
        let dip_h = cv.dip_h;

        // 0 Active Apps: Idle Dot
        if active_list.is_empty() {
            let root = RectF::new(0.5, 0.5, dip_w - 1.0, dip_h - 1.0);
            cv.fill_round_rect(root, 12.5, Color::argb(0xA8, 0x14, 0x14, 0x18));
            cv.stroke_round_rect(root, 12.5, 1.0, Color::argb(0x26, 0xFF, 0xFF, 0xFF));
            cv.fill_circle(11.0, dip_h * 0.5, 3.0, Color::rgb(0x71, 0x71, 0x7A));
            let lbl = tr(lang, "AI Idle");
            cv.draw_text(
                lbl,
                RectF::new(19.0, 0.0, dip_w - 25.0, dip_h),
                10.5,
                FontWeightKind::SemiBold,
                Color::rgb(0x9C, 0xA3, 0xAF),
                TextAlign::Left,
                true,
                false,
            );
            cv.hit(root, "pill:toggle", "", true);
            return;
        }

        let style = normalized_style(&cfg.pill_style);
        match style {
            "terrarium" => {
                let outer = RectF::new(0.5, 0.5, dip_w - 1.0, dip_h - 1.0);
                cv.fill_round_rect(outer, 9.0, Color::argb(0xB8, 0x10, 0x10, 0x16));
                cv.stroke_round_rect(outer, 9.0, 1.0, Color::argb(0x30, 0xFF, 0xFF, 0xFF));
            }
            "mascot-bars" => {
                let outer = RectF::new(0.5, 0.5, dip_w - 1.0, dip_h - 1.0);
                cv.fill_round_rect(outer, 14.5, Color::argb(0x8C, 0x14, 0x14, 0x1A));
                cv.stroke_round_rect(outer, 14.5, 1.0, Color::argb(0x2E, 0xFF, 0xFF, 0xFF));
            }
            "rings" => {
                let outer = RectF::new(0.5, 0.5, dip_w - 1.0, dip_h - 1.0);
                cv.fill_round_rect(outer, 15.0, Color::argb(0x9C, 0x12, 0x12, 0x18));
                cv.stroke_round_rect(outer, 15.0, 1.0, Color::argb(0x2E, 0xFF, 0xFF, 0xFF));
            }
            _ => {}
        }

        let t = self.tick;
        let rest_idle = cfg.mascots_rest_when_idle;
        let mut cursor_x = match style {
            "terrarium" => 3.0,
            "mascot-bars" => 9.0,
            "rings" => 8.0,
            _ => 0.0,
        };

        for (i, s) in active_list.iter().enumerate() {
            let is_focused = s.id == focused_app && flyout_open;
            let p5 = s.pct_5h.unwrap_or(s.pct);
            let col1 = level_color(p5 as f64).unwrap_or_else(|| parse_hex_or(&s.main_color, Color::rgb(0x4A, 0xDE, 0x80)));
            let col2 = s
                .pct_week
                .and_then(|pw| level_color(pw as f64))
                .unwrap_or_else(|| Color::rgb(0x60, 0xA5, 0xFA));
            let has_sec = cfg.pill_show_weekly && s.pct_week.is_some() && s.pct_5h.is_some();
            let (prim_txt, sec_opt) = pill_texts(cfg, s);
            let mut tip = format!("{} · {} · {}", s.title, s.model_badge, prim_txt);
            if let Some(pw) = s.pct_week.filter(|_| has_sec) {
                tip.push_str(&format!(" · {}", tr_fmt(lang, "week {0}%", &[&pw.to_string()])));
            }

            let walker = self
                .walkers
                .entry(s.id.clone())
                .or_insert_with(|| WalkerState {
                    x: 8.0 + ((i * 9) % 20) as f32,
                    dir: if i % 2 == 0 { 1 } else { -1 },
                    blink_at: 20 + i as u64 * 11,
                })
                .clone();

            let busy = s.busy > 0 || s.waiting > 0;
            let still = rest_idle && !busy;
            let blink = t == walker.blink_at || t == walker.blink_at + 1;
            let pulse_tick = if still {
                0
            } else if t % 10 < 5 {
                0
            } else {
                8
            };

            match style {
                "terrarium" => {
                    if i > 0 {
                        cv.fill_rect(cursor_x + 2.0, (dip_h - 22.0) * 0.5, 1.0, 22.0, Color::argb(0x28, 0xFF, 0xFF, 0xFF));
                        cursor_x += 5.0;
                    }
                    let lane_w = if has_sec { 102.0 } else { 88.0 };
                    let lane_h = 27.0;
                    let lane_y = (dip_h - lane_h) * 0.5;
                    let lane_rect = RectF::new(cursor_x, lane_y, lane_w, lane_h);

                    let top_c = if is_focused {
                        Color::argb(0x26, 0xFF, 0xFF, 0xFF)
                    } else {
                        Color::argb(0x08, 0xFF, 0xFF, 0xFF)
                    };
                    let bot_c = match s.id.as_str() {
                        "codex" => Color::argb(0x40, 0x06, 0x5F, 0x46),
                        "antigravity" => Color::argb(0x48, 0x4C, 0x1D, 0x95),
                        "openchamber" => Color::argb(0x44, 0x78, 0x35, 0x0F),
                        _ => Color::argb(0x44, 0x30, 0x4A, 0x8C),
                    };
                    cv.fill_vgrad_round_rect(lane_rect, 6.0, top_c, bot_c);
                    cv.stroke_round_rect(
                        lane_rect,
                        6.0,
                        1.0,
                        if is_focused {
                            Color::argb(0x48, 0xFF, 0xFF, 0xFF)
                        } else {
                            Color::argb(0x14, 0xFF, 0xFF, 0xFF)
                        },
                    );

                    // Strict hardware clip inside this app's bounded terrarium lane!
                    cv.push_clip(lane_rect);

                    for st in 0..3 {
                        cv.fill_rect(
                            cursor_x + 6.0 + st as f32 * 17.0,
                            lane_y + 3.0 + ((st * 5) % 9) as f32,
                            1.3,
                            1.3,
                            Color::argb(0x55, 0xF8, 0xFA, 0xFC),
                        );
                    }

                    let step_div = if busy { 2 } else { 4 };
                    let feet = if still {
                        "both"
                    } else if (t / step_div) % 2 == 0 {
                        "left"
                    } else {
                        "right"
                    };
                    let eyes = if blink {
                        "blink"
                    } else if busy {
                        "focus"
                    } else {
                        "open"
                    };
                    let mf = MascotFrame {
                        feet,
                        look: if still { 0 } else { walker.dir },
                        eyes,
                        ..MascotFrame::default()
                    };
                    let sk = active_skin(root_dir, cfg, &s.id);
                    let spr = render_mascot_frame(&s.id, &mf, &sk, pulse_tick, MINI_PX, MINI_PY);
                    let bob = if still {
                        0.0
                    } else if s.id == "antigravity" {
                        -1.2 * (t as f32 / 4.5).sin()
                    } else if busy && feet == "left" {
                        -0.8
                    } else {
                        0.0
                    };
                    let mx = cursor_x + (walker.x * 10.0).round() / 10.0;
                    let my = lane_y + 11.0 + bob;
                    cv.fill_pixel_rects(mx, my, &spr.body.1, spr.body.0);
                    cv.fill_pixel_rects(mx, my, &spr.visor.1, spr.visor.0);
                    cv.fill_pixel_rects(mx, my, &spr.eyes.1, spr.eyes.0);
                    cv.fill_pixel_rects(mx, my, &spr.accent.1, spr.accent.0);

                    // Right-side readout
                    let (tw1, _) = cv.engine.measure_text(&prim_txt, false, 11.0, FontWeightKind::SemiBold, 80.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|tx| cv.engine.measure_text(tx, false, 9.5, FontWeightKind::SemiBold, 80.0, false).0 + 1.0)
                        .unwrap_or(0.0);
                    let txt_left = cursor_x + lane_w - 6.0 - tw1 - tw2;
                    cv.draw_text(
                        &prim_txt,
                        RectF::new(txt_left, lane_y + 4.5, tw1 + 2.0, 15.0),
                        11.0,
                        FontWeightKind::SemiBold,
                        col1,
                        TextAlign::Left,
                        false,
                        false,
                    );
                    if let Some(ref stxt) = sec_opt {
                        cv.draw_text(
                            stxt,
                            RectF::new(txt_left + tw1 + 1.0, lane_y + 6.0, tw2 + 2.0, 14.0),
                            9.5,
                            FontWeightKind::SemiBold,
                            col2,
                            TextAlign::Left,
                            false,
                            false,
                        );
                    }

                    // Bottom 2px progress strip
                    let bar_total_w = lane_w - 8.0;
                    let bar_y = lane_y + lane_h - 4.0;
                    if let Some(pw) = s.pct_week.filter(|_| has_sec) {
                        let half_w = (bar_total_w - 2.0) * 0.5;
                        cv.fill_rect(cursor_x + 3.0, bar_y, half_w, 2.0, Color::argb(0x24, 0xFF, 0xFF, 0xFF));
                        cv.fill_rect(
                            cursor_x + 3.0,
                            bar_y,
                            (half_w * (p5 as f32 / 100.0)).clamp(0.0, half_w),
                            2.0,
                            col1,
                        );
                        let x2 = cursor_x + 5.0 + half_w;
                        cv.fill_rect(x2, bar_y, half_w, 2.0, Color::argb(0x24, 0xFF, 0xFF, 0xFF));
                        cv.fill_rect(
                            x2,
                            bar_y,
                            (half_w * (pw as f32 / 100.0)).clamp(0.0, half_w),
                            2.0,
                            col2,
                        );
                    } else {
                        cv.fill_rect(cursor_x + 3.0, bar_y, bar_total_w, 2.0, Color::argb(0x24, 0xFF, 0xFF, 0xFF));
                        cv.fill_rect(
                            cursor_x + 3.0,
                            bar_y,
                            (bar_total_w * (p5 as f32 / 100.0)).clamp(0.0, bar_total_w),
                            2.0,
                            col1,
                        );
                    }

                    cv.pop_clip();
                    cv.hit(lane_rect, format!("pill:app:{}", s.id), tip, true);
                    cursor_x += lane_w;
                }
                "mascot-bars" => {
                    if i > 0 {
                        cv.fill_rect(cursor_x + 6.0, (dip_h - 14.0) * 0.5, 1.0, 14.0, Color::argb(0x24, 0xFF, 0xFF, 0xFF));
                        cursor_x += 13.0;
                    }
                    let (tw1, _) = cv.engine.measure_text(&prim_txt, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|tx| cv.engine.measure_text(tx, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 1.0)
                        .unwrap_or(0.0);
                    let chip_w = 9.0 + 25.0 + 29.0 + tw1 + tw2;
                    let chip_rect = RectF::new(cursor_x, 3.0, chip_w, dip_h - 6.0);
                    if is_focused {
                        cv.fill_round_rect(chip_rect, 10.0, Color::argb(0x22, 0xFF, 0xFF, 0xFF));
                    }

                    let feet = if busy {
                        if (t / 2) % 2 == 0 {
                            "left"
                        } else {
                            "right"
                        }
                    } else {
                        "both"
                    };
                    let mf = MascotFrame {
                        feet,
                        eyes: if blink { "blink" } else { "open" },
                        ..MascotFrame::default()
                    };
                    let sk = active_skin(root_dir, cfg, &s.id);
                    let spr = render_mascot_frame(&s.id, &mf, &sk, pulse_tick, MINI_PX, MINI_PY);
                    let mx = cursor_x + 4.0;
                    let my = (dip_h - 12.5) * 0.5;
                    cv.fill_pixel_rects(mx, my, &spr.body.1, spr.body.0);
                    cv.fill_pixel_rects(mx, my, &spr.visor.1, spr.visor.0);
                    cv.fill_pixel_rects(mx, my, &spr.eyes.1, spr.eyes.0);
                    cv.fill_pixel_rects(mx, my, &spr.accent.1, spr.accent.0);

                    let bx = cursor_x + 29.0;
                    let by = if has_sec { (dip_h - 8.0) * 0.5 } else { (dip_h - 3.0) * 0.5 };
                    cv.fill_round_rect(RectF::new(bx, by, 24.0, 3.0), 1.5, Color::argb(0x26, 0xFF, 0xFF, 0xFF));
                    cv.fill_round_rect(
                        RectF::new(bx, by, (24.0 * (p5 as f32 / 100.0)).clamp(0.0, 24.0), 3.0),
                        1.5,
                        col1,
                    );
                    if let Some(pw) = s.pct_week.filter(|_| has_sec) {
                        cv.fill_round_rect(
                            RectF::new(bx, by + 5.5, 24.0, 2.5),
                            1.2,
                            Color::argb(0x20, 0xFF, 0xFF, 0xFF),
                        );
                        cv.fill_round_rect(
                            RectF::new(bx, by + 5.5, (24.0 * (pw as f32 / 100.0)).clamp(0.0, 24.0), 2.5),
                            1.2,
                            col2,
                        );
                    }

                    let tx = bx + 29.0;
                    cv.draw_text(
                        &prim_txt,
                        RectF::new(tx, 0.0, tw1 + 2.0, dip_h),
                        11.0,
                        FontWeightKind::SemiBold,
                        Color::rgb(0xF4, 0xF4, 0xF5),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if let Some(ref stxt) = sec_opt {
                        cv.draw_text(
                            stxt,
                            RectF::new(tx + tw1 + 1.0, 1.0, tw2 + 2.0, dip_h - 1.0),
                            9.5,
                            FontWeightKind::SemiBold,
                            col2,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    cv.hit(chip_rect, format!("pill:app:{}", s.id), tip, true);
                    cursor_x += chip_w;
                }
                "rings" => {
                    if i > 0 {
                        cv.fill_rect(cursor_x + 5.0, (dip_h - 14.0) * 0.5, 1.0, 14.0, Color::argb(0x20, 0xFF, 0xFF, 0xFF));
                        cursor_x += 11.0;
                    }
                    let (tw1, _) = cv.engine.measure_text(&prim_txt, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = sec_opt
                        .as_deref()
                        .map(|tx| cv.engine.measure_text(tx, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 1.0)
                        .unwrap_or(0.0);
                    let chip_w = 10.0 + 29.0 + tw1 + tw2;
                    let chip_rect = RectF::new(cursor_x, 3.0, chip_w, dip_h - 6.0);
                    if is_focused {
                        cv.fill_round_rect(chip_rect, 11.0, Color::argb(0x22, 0xFF, 0xFF, 0xFF));
                    }

                    let rcx = cursor_x + 16.0;
                    let rcy = dip_h * 0.5;
                    cv.stroke_circle(rcx, rcy, 9.75, 2.1, Color::argb(0x24, 0xFF, 0xFF, 0xFF));
                    cv.stroke_arc(rcx, rcy, 9.75, p5 as f32, 2.1, col1);
                    cv.stroke_circle(rcx, rcy, 6.55, 1.7, Color::argb(0x1A, 0xFF, 0xFF, 0xFF));
                    if let Some(pw) = s.pct_week.filter(|_| has_sec) {
                        cv.stroke_arc(rcx, rcy, 6.55, pw as f32, 1.7, col2);
                    }
                    let core_col = parse_hex_or(&s.pill_color, col1);
                    cv.fill_circle(rcx, rcy, 2.6, core_col);

                    let tx = cursor_x + 33.0;
                    cv.draw_text(
                        &prim_txt,
                        RectF::new(tx, 0.0, tw1 + 2.0, dip_h),
                        11.0,
                        FontWeightKind::SemiBold,
                        Color::WHITE,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if let Some(ref stxt) = sec_opt {
                        cv.draw_text(
                            stxt,
                            RectF::new(tx + tw1 + 1.0, 1.0, tw2 + 2.0, dip_h - 1.0),
                            9.5,
                            FontWeightKind::SemiBold,
                            col2,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    cv.hit(chip_rect, format!("pill:app:{}", s.id), tip, true);
                    cursor_x += chip_w;
                }
                _ => {
                    if i > 0 {
                        cursor_x += 5.0;
                    }
                    let (c_prim, c_sec) = pill_capsule_texts(cfg, s);
                    let (cw, _) = cv.engine.measure_text(&s.short, false, 10.5, FontWeightKind::Bold, 80.0, false);
                    let (tw1, _) = cv.engine.measure_text(&c_prim, false, 11.0, FontWeightKind::SemiBold, 120.0, false);
                    let tw2 = c_sec
                        .as_deref()
                        .map(|tx| cv.engine.measure_text(tx, false, 9.5, FontWeightKind::SemiBold, 120.0, false).0 + 2.0)
                        .unwrap_or(0.0);
                    let chip_w = 18.0 + 11.0 + cw + 4.0 + tw1 + tw2;
                    let chip_rect = RectF::new(cursor_x, 0.5, chip_w, dip_h - 1.0);

                    let brand = parse_hex_or(&s.pill_color, col1);
                    let top_a = if is_focused { 235 } else { 210 };
                    let top_c = Color::argb(top_a, 28, 28, 34);
                    let bot_c = Color::argb(
                        225,
                        (18.0 + brand.r as f32 * 0.16).min(255.0) as u8,
                        (18.0 + brand.g as f32 * 0.16).min(255.0) as u8,
                        (22.0 + brand.b as f32 * 0.16).min(255.0) as u8,
                    );
                    cv.fill_vgrad_round_rect(chip_rect, 13.5, top_c, bot_c);
                    cv.stroke_round_rect(
                        chip_rect,
                        13.5,
                        1.0,
                        if is_focused {
                            Color::argb(0x50, 0xFF, 0xFF, 0xFF)
                        } else {
                            Color::argb(0x28, 0xFF, 0xFF, 0xFF)
                        },
                    );

                    let dot_alpha = if busy {
                        (255.0 * (0.45 + 0.55 * (t as f32 / 3.0).sin().abs())) as u8
                    } else {
                        230
                    };
                    cv.fill_circle(cursor_x + 12.0, dip_h * 0.5, 3.0, brand.with_alpha(dot_alpha));

                    let code_x = cursor_x + 20.0;
                    cv.draw_text(
                        &s.short,
                        RectF::new(code_x, 0.0, cw + 2.0, dip_h),
                        10.5,
                        FontWeightKind::Bold,
                        Color::argb(0xBF, 0xFF, 0xFF, 0xFF),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let vx = code_x + cw + 4.0;
                    cv.draw_text(
                        &c_prim,
                        RectF::new(vx, 0.0, tw1 + 2.0, dip_h),
                        11.0,
                        FontWeightKind::SemiBold,
                        Color::WHITE,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if let Some(ref stxt) = c_sec {
                        cv.draw_text(
                            stxt,
                            RectF::new(vx + tw1 + 2.0, 0.0, tw2 + 2.0, dip_h),
                            9.5,
                            FontWeightKind::SemiBold,
                            col2,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    cv.hit(chip_rect, format!("pill:app:{}", s.id), tip, true);
                    cursor_x += chip_w;
                }
            }
        }

        if let Some((mx, my)) = hover_mouse {
            let tip_opt = cv
                .engine
                .measure_text("", false, 10.0, FontWeightKind::Regular, 10.0, false);
            let _ = tip_opt;
            let _ = (mx, my);
        }
    }
}

fn normalized_style(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mascot-bars" => "mascot-bars",
        "rings" => "rings",
        "capsules" => "capsules",
        _ => "terrarium",
    }
}

fn pill_texts(cfg: &Config, s: &ProviderSnapshot) -> (String, Option<String>) {
    let has_sec = cfg.pill_show_weekly && s.pct_week.is_some() && s.pct_5h.is_some();
    let prim = if let Some(p5) = s.pct_5h {
        format!("{}%", p5)
    } else if s.display_unit == "%" {
        format!("{}%", s.display_num)
    } else {
        s.display_num.clone()
    };
    let sec = if has_sec {
        s.pct_week.map(|pw| format!("·{}%", pw))
    } else {
        None
    };
    (prim, sec)
}

fn pill_capsule_texts(cfg: &Config, s: &ProviderSnapshot) -> (String, Option<String>) {
    let (prim, _) = pill_texts(cfg, s);
    let has_sec = cfg.pill_show_weekly && s.pct_week.is_some() && s.pct_5h.is_some();
    let sec = if has_sec {
        s.pct_week.map(|pw| format!("/{}%", pw))
    } else {
        None
    };
    (prim, sec)
}
