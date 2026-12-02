// Main Floating Usage Card UI (276px width + 8px shadow margin = 292px logical width).
// Matches widget.xaml + widget.ps1 + lib/history.ps1 + lib/online.ps1 1:1.

use std::path::Path;

use chrono::Local;

use crate::config::{Config, WIDGET_VERSION};
use crate::hearts::{
    heart_beat_scale, heart_rects, heart_tooltip, PixelRect, HEART_OFF, HEART_ON, HEART_PX,
};
use crate::history::{HistoryManager, HIST_CHART_HEIGHT};
use crate::i18n::{tr, tr_fmt};
use crate::mascot::{
    render_mascot_frame, MascotVisualState, MASCOT_PX, MASCOT_PY, MASCOT_SINK, MASCOT_W,
};
use crate::online::{
    format_service_status, format_session_list, is_newer_version, OnlineManager,
};
use crate::providers::ProviderSnapshot;
use crate::render::{Canvas, D2DEngine, FontWeightKind, RectF, TextAlign};
use crate::sky::SkyFrameOutput;
use crate::skins::Skin;
use crate::theme::{app_auto_surface, level_color, parse_hex_or, resolve_theme, Color};

pub const CARD_OUTER_MARGIN: f32 = 8.0;
pub const CARD_BORDER_W: f32 = 276.0;
pub const CARD_PAD_X: f32 = 12.0;
pub const CARD_CONTENT_W: f32 = 252.0;
pub const CARD_DIP_W: f32 = CARD_BORDER_W + CARD_OUTER_MARGIN * 2.0;

#[derive(Clone, Debug, Default)]
pub struct PanelBadgeInfo {
    pub visible: bool,
    pub icon_text: String,
    pub count_text: String,
    pub color: Color,
    pub tooltip: String,
}

pub struct CardDrawParams<'a> {
    pub cfg: &'a Config,
    pub root_dir: &'a Path,
    pub cur: &'a ProviderSnapshot,
    pub active_list: &'a [&'a ProviderSnapshot],
    pub idle_list: &'a [&'a ProviderSnapshot],
    pub mascot_vis: &'a MascotVisualState,
    pub skin: &'a Skin,
    pub sky_out: &'a SkyFrameOutput,
    pub online: &'a OnlineManager,
    pub history: &'a HistoryManager,
    pub panel_badge: &'a PanelBadgeInfo,
    pub hist_hover_x: Option<f32>,
    pub hover_tip: Option<(String, f32, f32)>,
}

/// Computes the exact height of the card in DIPs (including top/bottom 8px shadow margin)
/// and records the `MascotArea` width and `HistChart` top/left so input handlers know exact bounds.
#[derive(Clone, Copy, Debug, Default)]
pub struct CardLayoutMetrics {
    pub dip_w: f32,
    pub dip_h: f32,
    pub mascot_area: RectF,
    pub hist_chart: Option<RectF>,
}

pub fn measure_card(
    engine: &mut D2DEngine,
    cfg: &Config,
    cur: &ProviderSnapshot,
    active_count: usize,
    idle_count: usize,
    history: &HistoryManager,
) -> CardLayoutMetrics {
    let mut y = CARD_OUTER_MARGIN + 10.0;

    // Active switcher tabs
    if active_count > 1 {
        y += 22.0 + 7.0;
    }

    // Header row
    y += 18.0 + 6.0;

    // Hero row (Sky + Big Pct + Mascot)
    let hero_y = y;
    let num_txt = &cur.display_num;
    let (nw, _) = engine.measure_text(num_txt, false, 30.0, FontWeightKind::Regular, 180.0, false);
    let (uw, _) = engine.measure_text(&cur.display_unit, false, 13.0, FontWeightKind::Regular, 60.0, false);
    let metric_w = (2.0 + nw + 2.0 + uw + 8.0).clamp(44.0, 145.0);
    let mascot_area = RectF::new(
        CARD_OUTER_MARGIN + CARD_PAD_X + metric_w,
        hero_y,
        (CARD_CONTENT_W - metric_w).max(60.0),
        48.0,
    );
    if cfg.show_mascot || cfg.show_sky || true {
        y += 46.0 + 4.0;
    }

    // Main 6px bar + reset line
    y += 6.0 + 6.0;
    y += 15.0 + 9.0;

    // Secondary row 1 + bar
    y += 14.0 + 4.0 + 4.0 + 7.0;

    // Secondary row 2 + bar
    y += 14.0 + 4.0 + 4.0;

    // Sessions row
    if cfg.show_sessions {
        y += 9.0 + 14.0;
    }

    // Status line
    y += 8.0 + 14.0;

    // Service status line
    if cfg.show_status && !cur.status_page.is_empty() {
        y += 5.0 + 14.0;
    }

    let mut hist_chart_rect = None;

    // Details panel
    if cfg.expanded {
        y += 10.0;
        // Separator
        y += 1.0 + 8.0;

        if cfg.show_stats {
            y += 13.0 + 3.0; // header
            let (_, h1) = engine.measure_text(&cur.day_line1, false, 10.5, FontWeightKind::Regular, CARD_CONTENT_W, true);
            let (_, h2) = engine.measure_text(&cur.day_line2, false, 9.5, FontWeightKind::Regular, CARD_CONTENT_W, true);
            y += h1.max(14.0) + 2.0 + h2.max(13.0) + 8.0;
        }

        let has_hist = history.samples.contains_key(&cur.id)
            || matches!(cur.id.as_str(), "claude" | "antigravity" | "codex");
        if cfg.show_history && has_hist {
            y += 13.0 + 4.0; // LIMITS · 7 DAYS
            hist_chart_rect = Some(RectF::new(
                CARD_OUTER_MARGIN + CARD_PAD_X,
                y,
                CARD_CONTENT_W,
                HIST_CHART_HEIGHT,
            ));
            y += HIST_CHART_HEIGHT + 2.0 + 12.0 + 1.0 + 14.0 + 8.0;

            if cur.id == "claude" {
                let proj_rows = match history.top_projects() {
                    Some(ref list) if list.is_empty() => 0,
                    Some(ref list) => list.len(),
                    None => 1, // "Counting..."
                };
                if proj_rows > 0 {
                    y += 13.0 + 4.0 + (proj_rows as f32 * 16.0) + 6.0;
                }
            }
        }

        // Versions block
        y += 13.0 + 3.0 + 14.0 + 2.0 + 14.0 + 8.0;

        // Idle Peek list
        y += 13.0 + 4.0;
        let idle_rows = idle_count.max(1);
        y += idle_rows as f32 * 16.0 + 4.0;
    }

    // Footer
    y += 7.0 + 13.0 + 11.0 + CARD_OUTER_MARGIN;

    CardLayoutMetrics {
        dip_w: CARD_DIP_W,
        dip_h: y.ceil(),
        mascot_area,
        hist_chart: hist_chart_rect,
    }
}

pub fn draw_card(cv: &mut Canvas<'_>, p: &CardDrawParams<'_>, layout: &CardLayoutMetrics) {
    // The Cyberpunk secret: the bars twitch to random widths while the card is haywire
    let hay: [f32; 3] = if cv.haywire > 0.0 { [cv.rand01(), cv.rand01(), cv.rand01()] } else { [-1.0; 3] };
    let cfg = p.cfg;
    let lang = &cfg.language;
    let cur = p.cur;

    // Resolve surface & border colors
    let theme = resolve_theme(p.root_dir, cfg);
    let (surf_col, bord_col) = if cfg.theme.trim().eq_ignore_ascii_case("auto") {
        app_auto_surface(&cur.id)
    } else {
        (theme.surface, theme.border)
    };

    // Soft multi-step drop shadow behind RootBorder
    let card_r = RectF::new(
        CARD_OUTER_MARGIN,
        CARD_OUTER_MARGIN,
        CARD_BORDER_W,
        layout.dip_h - CARD_OUTER_MARGIN * 2.0,
    );
    for (expand, dy, alpha) in [(5.0f32, 2.5f32, 18u8), (3.0, 2.0, 34), (1.5, 1.0, 52)] {
        cv.fill_round_rect(
            RectF::new(
                card_r.x - expand,
                card_r.y - expand + dy,
                card_r.w + expand * 2.0,
                card_r.h + expand * 2.0,
            ),
            10.0 + expand,
            Color::argb(alpha, 0, 0, 0),
        );
    }

    // RootBorder background
    cv.fill_round_rect(card_r, 10.0, surf_col);

    // Clip interior for theme pattern & seasonal scene backdrop
    cv.push_clip(RectF::new(card_r.x + 1.0, card_r.y + 1.0, card_r.w - 2.0, card_r.h - 2.0));
    if theme.pattern == "dots" {
        let mut py = card_r.y + 6.0;
        while py < card_r.y + card_r.h {
            let mut px = card_r.x + 6.0;
            while px < card_r.x + card_r.w {
                cv.fill_rect(px, py, 1.5, 1.5, theme.pattern_color);
                px += 14.0;
            }
            py += 14.0;
        }
    }
    for bd in &p.sky_out.backdrop_items {
        cv.fill_rect(card_r.x + bd.x, card_r.y + bd.y, bd.w, bd.h, bd.color);
    }
    if let Some(sc) = &p.sky_out.scene {
        draw_scene_ops(cv, &sc.back, card_r.x, card_r.y);
    }
    cv.pop_clip();

    cv.stroke_round_rect(card_r, 10.0, 1.0, bord_col);

    // Whole card background is draggable when clicked outside interactive buttons
    cv.hit(card_r, "card:drag", "", false);

    let x0 = CARD_OUTER_MARGIN + CARD_PAD_X;
    let mut y = CARD_OUTER_MARGIN + 10.0;

    let hero_col = level_color(cur.pct as f64)
        .unwrap_or_else(|| parse_hex_or(&cur.main_color, Color::rgb(0x4A, 0xDE, 0x80)));

    // 1. Active-Only App Switcher Strip
    if p.active_list.len() > 1 {
        let mut tx = x0;
        for s in p.active_list {
            let is_sel = s.id == cur.id;
            let unit = if s.display_unit == "%" { "%" } else { "" };
            let label = format!("{} {}{}", s.short, s.display_num, unit);
            let (lw, _) = cv
                .engine
                .measure_text(&label, true, 9.5, FontWeightKind::SemiBold, 110.0, false);
            let tab_w = 12.0 + 9.5 + lw;
            let tab_r = RectF::new(tx, y, tab_w, 18.0);
            cv.fill_round_rect(
                tab_r,
                4.0,
                if is_sel {
                    Color::argb(0x26, 0xFF, 0xFF, 0xFF)
                } else {
                    Color::argb(0x0D, 0xFF, 0xFF, 0xFF)
                },
            );
            let dot_c = parse_hex_or(&s.pill_color, hero_col);
            cv.fill_circle(tx + 8.5, y + 9.0, 2.75, dot_c);
            cv.draw_text_ex(
                &label,
                true,
                RectF::new(tx + 15.0, y, lw + 4.0, 18.0),
                9.5,
                FontWeightKind::SemiBold,
                if is_sel {
                    Color::WHITE
                } else {
                    Color::rgb(0x9C, 0xA3, 0xAF)
                },
                TextAlign::Left,
                true,
                false,
            );
            cv.hit(tab_r, format!("card:tab:{}", s.id), "", true);
            tx += tab_w + 4.0;
        }
        cv.fill_rect(x0, y + 21.0, CARD_CONTENT_W, 1.0, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
        y += 29.0;
    }

    // 2. Header Row: Title + Model Badge + TipBadge + Hearts + Window Controls
    let hdr_h = 18.0;
    let mut right_x = x0 + CARD_CONTENT_W;

    // Exit ✕
    let btn_exit = RectF::new(right_x - 14.0, y, 14.0, hdr_h);
    cv.draw_text(
        "\u{2715}",
        btn_exit,
        10.5,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Center,
        true,
        false,
    );
    cv.hit(btn_exit, "card:exit", tr(lang, "Exit widget"), true);
    right_x -= 20.0;

    // Hide –
    let btn_hide = RectF::new(right_x - 14.0, y, 14.0, hdr_h);
    cv.draw_text(
        "\u{2013}",
        btn_hide,
        13.0,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Center,
        true,
        false,
    );
    cv.hit(btn_hide, "card:hide", tr(lang, "Collapse to taskbar pill"), true);
    right_x -= 20.0;

    // Toggle details ▾ / ▴
    let btn_toggle = RectF::new(right_x - 14.0, y, 14.0, hdr_h);
    cv.draw_text(
        if cfg.expanded { "\u{25B4}" } else { "\u{25BE}" },
        btn_toggle,
        11.0,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Center,
        true,
        false,
    );
    cv.hit(btn_toggle, "card:toggle", tr(lang, "Toggle 24h / 7d details"), true);
    right_x -= 20.0;

    // Settings ⚙
    let btn_set = RectF::new(right_x - 15.0, y, 15.0, hdr_h);
    cv.draw_text(
        "\u{2699}",
        btn_set,
        11.5,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Center,
        true,
        false,
    );
    cv.hit(
        btn_set,
        "card:settings",
        tr(lang, "Customize skins, themes & per-app settings"),
        true,
    );
    right_x -= 22.0;

    // 3 Tamagotchi Pixel Hearts
    let halves = p.mascot_vis.halves;
    let beat = heart_beat_scale(halves, (Local::now().timestamp_millis() / 80) as u64);
    let h_px = HEART_PX * beat;
    let full_heart = heart_rects(6, h_px);
    let half_heart = heart_rects(3, h_px);
    let hearts_w = 3.0 * (7.0 * HEART_PX) + 5.0;
    let hx0 = right_x - hearts_w;
    let hy0 = y + (hdr_h - 6.0 * h_px) * 0.5;
    for i in 0..3 {
        let cell_x = hx0 + i as f32 * (7.0 * HEART_PX + 2.5);
        cv.fill_pixel_rects(cell_x, hy0, &full_heart, HEART_OFF);
        let rem = halves as i32 - 2 * i as i32;
        if rem >= 2 {
            cv.fill_pixel_rects(cell_x, hy0, &full_heart, HEART_ON);
        } else if rem == 1 {
            cv.fill_pixel_rects(cell_x, hy0, &half_heart, HEART_ON);
        }
    }
    cv.hit(
        RectF::new(hx0 - 2.0, y, hearts_w + 4.0, hdr_h),
        "card:noop",
        heart_tooltip(cur.pct as f64, halves),
        false,
    );
    right_x = hx0 - 9.0;

    // Clawd Side Panel Badge (left of hearts)
    if p.panel_badge.visible {
        let count_w = if p.panel_badge.count_text.is_empty() {
            0.0
        } else {
            cv.engine
                .measure_text(&p.panel_badge.count_text, false, 9.5, FontWeightKind::SemiBold, 40.0, false)
                .0
                + 3.0
        };
        let bw = 13.0 + count_w;
        let bx = right_x - bw;
        let b_rect = RectF::new(bx - 2.0, y, bw + 4.0, hdr_h);
        cv.draw_text(
            &p.panel_badge.icon_text,
            RectF::new(bx, y, 13.0, hdr_h),
            10.5,
            FontWeightKind::SemiBold,
            p.panel_badge.color,
            TextAlign::Center,
            true,
            false,
        );
        if !p.panel_badge.count_text.is_empty() {
            cv.draw_text(
                &p.panel_badge.count_text,
                RectF::new(bx + 13.0, y, count_w + 2.0, hdr_h),
                9.5,
                FontWeightKind::SemiBold,
                p.panel_badge.color,
                TextAlign::Left,
                true,
                false,
            );
        }
        cv.hit(b_rect, "card:panel", p.panel_badge.tooltip.clone(), true);
        right_x = bx - 8.0;
    }

    // Left side of header: LblAppTitle + ModelBadge
    let avail_left_w = (right_x - x0).max(50.0);
    let (title_w, _) = cv
        .engine
        .measure_text(&cur.title, false, 9.5, FontWeightKind::SemiBold, avail_left_w, false);
    let t_draw_w = title_w.min(avail_left_w - 40.0).max(30.0);
    cv.draw_text(
        &cur.title,
        RectF::new(x0, y, t_draw_w + 2.0, hdr_h),
        9.5,
        FontWeightKind::SemiBold,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Left,
        true,
        false,
    );

    let badge_max_w = (avail_left_w - t_draw_w - 6.0).clamp(24.0, 86.0);
    let (mb_w, _) = cv
        .engine
        .measure_text(&cur.model_badge, true, 8.5, FontWeightKind::Bold, badge_max_w, false);
    let mb_box_w = (mb_w + 8.0).min(badge_max_w + 6.0);
    let mb_rect = RectF::new(x0 + t_draw_w + 5.0, y + 2.0, mb_box_w, hdr_h - 4.0);
    cv.fill_round_rect(mb_rect, 3.0, Color::argb(0x1F, 0xFF, 0xFF, 0xFF));
    cv.draw_text_ex(
        &cur.model_badge,
        true,
        RectF::new(mb_rect.x + 4.0, mb_rect.y, mb_rect.w - 8.0, mb_rect.h),
        8.5,
        FontWeightKind::Bold,
        hero_col,
        TextAlign::Left,
        true,
        false,
    );

    y += hdr_h + 6.0;

    // 3. Hero Row: Sky + Big Metric + Interactive Mascot
    let sky_rect = RectF::new(x0, y, CARD_CONTENT_W, 48.0);
    if cfg.show_sky {
        cv.fill_vgrad_round_rect(sky_rect, 4.0, p.sky_out.grad_top, p.sky_out.grad_bot);
        cv.push_clip(sky_rect);
        if let Some((gx, gy, gr, gcol)) = p.sky_out.sun_glow {
            cv.fill_radial_glow(sky_rect.x + gx, sky_rect.y + gy, gr, gcol);
        }
        for item in &p.sky_out.rects {
            cv.fill_rect(sky_rect.x + item.x, sky_rect.y + item.y, item.w, item.h, item.color);
        }
        if let Some(sc) = &p.sky_out.scene {
            draw_scene_ops(cv, &sc.sky, sky_rect.x, sky_rect.y);
        }
        cv.pop_clip();
        if !p.sky_out.tooltip.is_empty() {
            cv.hit(sky_rect, "card:drag", p.sky_out.tooltip.clone(), false);
        }
    }

    // Big Headline Number + Unit
    let (nw, _) = cv
        .engine
        .measure_text(&cur.display_num, false, 30.0, FontWeightKind::Regular, 180.0, false);
    cv.draw_text(
        &cur.display_num,
        RectF::new(x0 + 2.0, y + 7.0, nw + 4.0, 40.0),
        30.0,
        FontWeightKind::Regular,
        hero_col,
        TextAlign::Left,
        false,
        false,
    );
    if !cur.display_unit.is_empty() {
        cv.draw_text(
            &cur.display_unit,
            RectF::new(x0 + 4.0 + nw, y + 23.0, 52.0, 20.0),
            13.0,
            FontWeightKind::Regular,
            Color::rgb(0x8B, 0x8B, 0x94),
            TextAlign::Left,
            false,
            false,
        );
    }

    // Mascot Area
    let ma = layout.mascot_area;
    if cfg.show_mascot {
        cv.push_clip(RectF::new(ma.x - 4.0, ma.y - 6.0, ma.w + 8.0, ma.h + 8.0));
        let mv = p.mascot_vis;
        let spr = render_mascot_frame(
            &cur.id,
            &mv.frame,
            p.skin,
            (Local::now().timestamp_millis() / 60) as u64,
            MASCOT_PX,
            MASCOT_PY,
        );
        let sprite_h = 12.0 * MASCOT_PY;
        let mx = ma.x + mv.x;
        let my = ma.y + ma.h - sprite_h - (mv.lift - MASCOT_SINK);

        cv.fill_pixel_rects(mx, my, &spr.body.1, spr.body.0);
        cv.fill_pixel_rects(mx, my, &spr.visor.1, spr.visor.0);
        cv.fill_pixel_rects(mx, my, &spr.eyes.1, spr.eyes.0);
        cv.fill_pixel_rects(mx, my, &spr.accent.1, spr.accent.0);
        cv.fill_pixel_rects(mx, my, &spr.fx, Color::rgb(0x6B, 0x72, 0x80));
        cv.fill_pixel_rects(mx, my, &spr.sand, Color::rgb(0xB8, 0x95, 0x5E));
        for (lcol, lrects) in &spr.skin_layers {
            cv.fill_pixel_rects(mx, my, lrects, *lcol);
        }

        if let Some((sx, sy, salpha)) = mv.sweat {
            cv.fill_rect(
                mx + sx,
                my + sy,
                3.0,
                4.5,
                Color::rgb(0x7D, 0xD3, 0xFC).with_alpha((salpha * 255.0) as u8),
            );
        }
        for &(ox, obot, ocol) in &mv.orbits {
            cv.fill_rect(ma.x + ox, ma.y + ma.h - obot - 2.6, 2.6, 2.6, ocol);
        }
        for &(dx, dbot, dalpha) in &mv.dust {
            cv.fill_rect(
                ma.x + dx,
                ma.y + ma.h - dbot - 2.0,
                2.0,
                2.0,
                Color::rgb(0x8B, 0x8B, 0x94).with_alpha((dalpha * 255.0) as u8),
            );
        }
        for &(cx, cbot, ccol) in &mv.confetti {
            cv.fill_rect(ma.x + cx, ma.y + ma.h - cbot - 2.5, 2.0, 2.5, ccol);
        }
        if let Some((zx, zbot, zsz, zalpha)) = mv.zzz {
            cv.draw_text(
                "z",
                RectF::new(ma.x + zx, ma.y + ma.h - zbot - 14.0, 14.0, 14.0),
                zsz,
                FontWeightKind::SemiBold,
                Color::rgb(0x8B, 0x8B, 0x94).with_alpha((zalpha * 255.0) as u8),
                TextAlign::Left,
                false,
                false,
            );
        }
        if !mv.bubble.is_empty() {
            let bcol = if mv.bubble == "?" {
                Color::rgb(0xFB, 0xBF, 0x24)
            } else {
                Color::rgb(0x4A, 0xDE, 0x80)
            };
            let bob = 1.5 * ((Local::now().timestamp_millis() as f32 / 180.0).sin());
            cv.draw_text(
                &mv.bubble,
                RectF::new(
                    ma.x + mv.x + MASCOT_W * 0.5 - 7.0,
                    ma.y + ma.h - (22.0 + mv.lift + bob) - 14.0,
                    14.0,
                    14.0,
                ),
                11.0,
                FontWeightKind::Bold,
                bcol,
                TextAlign::Center,
                false,
                false,
            );
        }
        if let Some((lx, lbot, lalpha)) = mv.love {
            let love_px: Vec<PixelRect> = heart_rects(6, HEART_PX);
            cv.fill_pixel_rects(
                ma.x + lx,
                ma.y + ma.h - lbot - 9.0,
                &love_px,
                HEART_ON.with_alpha((lalpha * 255.0) as u8),
            );
        }
        if !mv.soul.is_empty() {
            cv.fill_pixel_rects(
                mx + 9.5 * MASCOT_PX,
                ma.y + 44.0 - (mv.lift + 6.0 * MASCOT_PY),
                &mv.soul,
                Color::rgb(0xF4, 0xF4, 0xF5).with_alpha(190),
            );
        }
        if !mv.tag.is_empty() {
            cv.draw_text_ex(
                &mv.tag,
                true,
                RectF::new(ma.x, ma.y, ma.w, 12.0),
                8.0,
                FontWeightKind::Regular,
                Color::rgb(0x8B, 0x8B, 0x94),
                TextAlign::Left,
                false,
                false,
            );
        }
        cv.pop_clip();
        cv.hit(
            ma,
            "card:mascot",
            tr(lang, "Left-click to pet! Right-click for skins & animations"),
            true,
        );
    }

    y += 50.0;

    // 4. Main Progress Bar (6px) + Reset Line
    cv.fill_round_rect(
        RectF::new(x0, y, CARD_CONTENT_W, 6.0),
        3.0,
        Color::argb(0x26, 0xFF, 0xFF, 0xFF),
    );
    let main_w = if hay[0] >= 0.0 { CARD_CONTENT_W * hay[0] } else { (CARD_CONTENT_W * (cur.pct as f32 / 100.0)).clamp(0.0, CARD_CONTENT_W) };
    cv.fill_round_rect(RectF::new(x0, y, main_w, 6.0), 3.0, hero_col);
    y += 12.0;

    cv.draw_text(
        &cur.reset_line,
        RectF::new(x0, y, CARD_CONTENT_W, 16.0),
        11.0,
        FontWeightKind::Regular,
        Color::rgb(0xD4, 0xD4, 0xD8),
        TextAlign::Left,
        false,
        false,
    );
    y += 24.0;

    // 5. Secondary Row 1 (honors custom Accent color)
    cv.draw_text(
        &cur.row1_lbl,
        RectF::new(x0, y, CARD_CONTENT_W * 0.58, 14.0),
        9.0,
        FontWeightKind::SemiBold,
        Color::rgb(0x6B, 0x72, 0x80),
        TextAlign::Left,
        true,
        false,
    );
    cv.draw_text(
        &cur.row1_val,
        RectF::new(x0 + CARD_CONTENT_W * 0.42, y, CARD_CONTENT_W * 0.58, 14.0),
        10.0,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Right,
        true,
        false,
    );
    y += 18.0;

    let r1_col = if !cfg.accent.trim().is_empty() {
        parse_hex_or(&cfg.accent, theme.accent)
    } else {
        parse_hex_or(&cur.row1_color, theme.accent)
    };
    cv.fill_round_rect(
        RectF::new(x0, y, CARD_CONTENT_W, 4.0),
        2.0,
        Color::argb(0x26, 0xFF, 0xFF, 0xFF),
    );
    cv.fill_round_rect(
        RectF::new(
            x0,
            y,
            if hay[1] >= 0.0 { CARD_CONTENT_W * hay[1] } else { (CARD_CONTENT_W * (cur.row1_pct as f32 / 100.0)).clamp(0.0, CARD_CONTENT_W) },
            4.0,
        ),
        2.0,
        r1_col,
    );
    y += 11.0;

    // 6. Secondary Row 2
    cv.draw_text(
        &cur.row2_lbl,
        RectF::new(x0, y, CARD_CONTENT_W * 0.58, 14.0),
        9.0,
        FontWeightKind::SemiBold,
        Color::rgb(0x6B, 0x72, 0x80),
        TextAlign::Left,
        true,
        false,
    );
    cv.draw_text(
        &cur.row2_val,
        RectF::new(x0 + CARD_CONTENT_W * 0.42, y, CARD_CONTENT_W * 0.58, 14.0),
        10.0,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Right,
        true,
        false,
    );
    y += 18.0;

    let r2_col = parse_hex_or(&cur.row2_color, Color::rgb(0xA7, 0x8B, 0xFA));
    cv.fill_round_rect(
        RectF::new(x0, y, CARD_CONTENT_W, 4.0),
        2.0,
        Color::argb(0x26, 0xFF, 0xFF, 0xFF),
    );
    cv.fill_round_rect(
        RectF::new(
            x0,
            y,
            if hay[2] >= 0.0 { CARD_CONTENT_W * hay[2] } else { (CARD_CONTENT_W * (cur.row2_pct as f32 / 100.0)).clamp(0.0, CARD_CONTENT_W) },
            4.0,
        ),
        2.0,
        r2_col,
    );
    y += 4.0;

    // 7. Sessions Row
    if cfg.show_sessions {
        y += 9.0;
        let sess_rect = RectF::new(x0, y, CARD_CONTENT_W, 14.0);
        cv.draw_text(
            tr(lang, "SESSIONS"),
            RectF::new(x0, y, 80.0, 14.0),
            9.0,
            FontWeightKind::SemiBold,
            Color::rgb(0x6B, 0x72, 0x80),
            TextAlign::Left,
            true,
            false,
        );
        cv.draw_text(
            &cur.sessions_txt,
            RectF::new(x0 + 70.0, y, CARD_CONTENT_W - 70.0, 14.0),
            10.0,
            FontWeightKind::Regular,
            Color::rgb(0x8B, 0x8B, 0x94),
            TextAlign::Right,
            true,
            false,
        );
        let sess_tip = if cur.id == "claude" {
            format_session_list(&cur.sessions_list, lang)
        } else {
            cur.sessions_txt.clone()
        };
        cv.hit(sess_rect, "card:drag", sess_tip, false);
        y += 14.0;
    }

    // 8. Status Line
    y += 8.0;
    cv.fill_circle(
        x0 + 3.5,
        y + 7.5,
        3.5,
        if cur.active {
            hero_col
        } else {
            Color::rgb(0x71, 0x71, 0x7A)
        },
    );
    cv.draw_text(
        &cur.status_txt,
        RectF::new(x0 + 13.0, y, CARD_CONTENT_W - 13.0, 14.0),
        10.0,
        FontWeightKind::Regular,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Left,
        true,
        false,
    );
    y += 14.0;

    // 9. Service Status Row
    if cfg.show_status && !cur.status_page.is_empty() {
        y += 5.0;
        let svc_raw = p.online.service_status(&cur.status_page);
        let svc = format_service_status(svc_raw.as_ref(), &cur.status_page, lang);
        let svc_rect = RectF::new(x0, y, CARD_CONTENT_W, 14.0);
        cv.fill_circle(x0 + 3.5, y + 7.5, 3.5, svc.color);
        cv.draw_text(
            &svc.text,
            RectF::new(x0 + 13.0, y, CARD_CONTENT_W - 13.0, 14.0),
            10.0,
            FontWeightKind::Regular,
            Color::rgb(0x8B, 0x8B, 0x94),
            TextAlign::Left,
            true,
            false,
        );
        cv.hit(
            svc_rect,
            format!("card:url:{}", cur.status_page),
            svc.tip,
            true,
        );
        y += 14.0;
    }

    // 10. Expandable Details Block
    if cfg.expanded {
        y += 10.0;
        cv.fill_rect(x0, y, CARD_CONTENT_W, 1.0, Color::argb(0x1A, 0xFF, 0xFF, 0xFF));
        y += 9.0;

        if cfg.show_stats {
            cv.draw_text(
                tr(lang, "LAST 24 HOURS · THIS PC"),
                RectF::new(x0, y, CARD_CONTENT_W, 13.0),
                9.0,
                FontWeightKind::SemiBold,
                Color::rgb(0x6B, 0x72, 0x80),
                TextAlign::Left,
                false,
                false,
            );
            y += 16.0;

            let (_, h1) = cv.engine.measure_text(
                &cur.day_line1,
                false,
                10.5,
                FontWeightKind::Regular,
                CARD_CONTENT_W,
                true,
            );
            let h1 = h1.max(14.0);
            cv.draw_text(
                &cur.day_line1,
                RectF::new(x0, y, CARD_CONTENT_W, h1),
                10.5,
                FontWeightKind::Regular,
                Color::rgb(0xD4, 0xD4, 0xD8),
                TextAlign::Left,
                false,
                true,
            );
            y += h1 + 2.0;

            let (_, h2) = cv.engine.measure_text(
                &cur.day_line2,
                false,
                9.5,
                FontWeightKind::Regular,
                CARD_CONTENT_W,
                true,
            );
            let h2 = h2.max(13.0);
            cv.draw_text(
                &cur.day_line2,
                RectF::new(x0, y, CARD_CONTENT_W, h2),
                9.5,
                FontWeightKind::Regular,
                Color::rgb(0x8B, 0x8B, 0x94),
                TextAlign::Left,
                false,
                true,
            );
            y += h2 + 8.0;
        }

        // 7-day History Chart + Claude Top Projects
        let has_hist = p.history.samples.contains_key(&cur.id)
            || matches!(cur.id.as_str(), "claude" | "antigravity" | "codex");
        if cfg.show_history && has_hist {
            cv.draw_text(
                tr(lang, "LIMITS · 7 DAYS"),
                RectF::new(x0, y, CARD_CONTENT_W, 13.0),
                9.0,
                FontWeightKind::SemiBold,
                Color::rgb(0x6B, 0x72, 0x80),
                TextAlign::Left,
                false,
                false,
            );
            y += 17.0;

            let chart_rect = RectF::new(x0, y, CARD_CONTENT_W, HIST_CHART_HEIGHT);
            let geo = p.history.build_chart(&cur.id, CARD_CONTENT_W, lang);

            cv.push_clip(chart_rect);
            for &dx in &geo.day_lines {
                cv.draw_line(
                    x0 + dx,
                    y,
                    x0 + dx,
                    y + HIST_CHART_HEIGHT,
                    1.0,
                    Color::argb(0x1A, 0xFF, 0xFF, 0xFF),
                );
            }
            for run in &geo.week_runs {
                cv.stroke_polyline(run, x0, y, 1.2, Color::rgb(0x60, 0xA5, 0xFA));
            }
            for run in &geo.session_runs {
                cv.fill_area_under_polyline(
                    run,
                    x0,
                    y,
                    HIST_CHART_HEIGHT,
                    Color::argb(0x26, 0x4A, 0xDE, 0x80),
                );
                cv.stroke_polyline(run, x0, y, 1.2, Color::rgb(0x4A, 0xDE, 0x80));
            }
            if let Some(hx) = p.hist_hover_x {
                let cx = hx.clamp(0.0, CARD_CONTENT_W);
                cv.draw_line(
                    x0 + cx,
                    y,
                    x0 + cx,
                    y + HIST_CHART_HEIGHT,
                    1.0,
                    Color::argb(0x66, 0xFF, 0xFF, 0xFF),
                );
            }
            cv.pop_clip();
            cv.hit(chart_rect, "card:hist", "", false);

            y += HIST_CHART_HEIGHT + 2.0;

            // Weekday labels under chart
            for (lx, lw, lname) in &geo.day_labels {
                cv.draw_text(
                    lname,
                    RectF::new(x0 + *lx, y, *lw, 12.0),
                    8.0,
                    FontWeightKind::Regular,
                    Color::rgb(0x52, 0x52, 0x5B),
                    TextAlign::Center,
                    false,
                    false,
                );
            }
            y += 13.0;

            // Legend or hover caption
            if let Some(hx) = p.hist_hover_x {
                let cap = p.history.hover_caption(&cur.id, hx, CARD_CONTENT_W, lang);
                cv.draw_text(
                    &cap,
                    RectF::new(x0, y, CARD_CONTENT_W, 14.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x8B, 0x8B, 0x94),
                    TextAlign::Left,
                    false,
                    false,
                );
            } else if !geo.has_samples {
                cv.draw_text(
                    tr(lang, "No readings yet - the chart fills in as the widget runs"),
                    RectF::new(x0, y, CARD_CONTENT_W, 14.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x8B, 0x8B, 0x94),
                    TextAlign::Left,
                    false,
                    false,
                );
            } else {
                cv.draw_text(
                    "\u{2501}",
                    RectF::new(x0, y, 14.0, 14.0),
                    9.5,
                    FontWeightKind::Bold,
                    Color::rgb(0x4A, 0xDE, 0x80),
                    TextAlign::Left,
                    false,
                    false,
                );
                let l5 = tr(lang, "5-hour");
                let (w5, _) = cv
                    .engine
                    .measure_text(l5, false, 9.5, FontWeightKind::Regular, 100.0, false);
                cv.draw_text(
                    l5,
                    RectF::new(x0 + 13.0, y, w5 + 4.0, 14.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x8B, 0x8B, 0x94),
                    TextAlign::Left,
                    false,
                    false,
                );
                let wx = x0 + 13.0 + w5 + 14.0;
                cv.draw_text(
                    "\u{2501}",
                    RectF::new(wx, y, 14.0, 14.0),
                    9.5,
                    FontWeightKind::Bold,
                    Color::rgb(0x60, 0xA5, 0xFA),
                    TextAlign::Left,
                    false,
                    false,
                );
                cv.draw_text(
                    tr(lang, "week"),
                    RectF::new(wx + 13.0, y, 100.0, 14.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x8B, 0x8B, 0x94),
                    TextAlign::Left,
                    false,
                    false,
                );
            }
            y += 22.0;

            // Claude Top Projects
            if cur.id == "claude" {
                let top_opt = p.history.top_projects();
                let show_proj = match top_opt {
                    Some(ref v) => !v.is_empty(),
                    None => true,
                };
                if show_proj {
                    let ph_rect = RectF::new(x0, y, CARD_CONTENT_W, 13.0);
                    cv.draw_text(
                        tr(lang, "PROJECTS · 7 DAYS"),
                        ph_rect,
                        9.0,
                        FontWeightKind::SemiBold,
                        Color::rgb(0x6B, 0x72, 0x80),
                        TextAlign::Left,
                        false,
                        false,
                    );
                    cv.hit(
                        ph_rect,
                        "card:drag",
                        tr(
                            lang,
                            "Estimated from Claude Code's transcripts on this PC: tokens weighted by the model's price",
                        ),
                        false,
                    );
                    y += 17.0;

                    match top_opt {
                        None => {
                            cv.draw_text(
                                tr(lang, "Counting..."),
                                RectF::new(x0, y, CARD_CONTENT_W, 14.0),
                                10.0,
                                FontWeightKind::Regular,
                                Color::rgb(0x6B, 0x72, 0x80),
                                TextAlign::Left,
                                false,
                                false,
                            );
                            y += 22.0;
                        }
                        Some(list) => {
                            for pr in list {
                                let row_r = RectF::new(x0, y, CARD_CONTENT_W, 14.0);
                                let name_w = CARD_CONTENT_W - 112.0;
                                cv.draw_text(
                                    &pr.name,
                                    RectF::new(x0, y, name_w, 14.0),
                                    10.0,
                                    FontWeightKind::Regular,
                                    Color::rgb(0xD4, 0xD4, 0xD8),
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                                let bx = x0 + CARD_CONTENT_W - 104.0;
                                cv.fill_round_rect(
                                    RectF::new(bx, y + 5.0, 70.0, 4.0),
                                    2.0,
                                    Color::argb(0x26, 0xFF, 0xFF, 0xFF),
                                );
                                cv.fill_round_rect(
                                    RectF::new(bx, y + 5.0, (70.0 * pr.share_pct / 100.0).max(2.0), 4.0),
                                    2.0,
                                    Color::rgb(0xD7, 0x77, 0x57),
                                );
                                cv.draw_text(
                                    &format!("{:.0}%", pr.share_pct),
                                    RectF::new(x0 + CARD_CONTENT_W - 32.0, y, 32.0, 14.0),
                                    10.0,
                                    FontWeightKind::Regular,
                                    Color::rgb(0x8B, 0x8B, 0x94),
                                    TextAlign::Right,
                                    true,
                                    false,
                                );
                                cv.hit(row_r, "card:drag", pr.path, false);
                                y += 16.0;
                            }
                            y += 6.0;
                        }
                    }
                }
            }
        }

        // Versions Block
        cv.draw_text(
            tr(lang, "VERSIONS"),
            RectF::new(x0, y, CARD_CONTENT_W, 13.0),
            9.0,
            FontWeightKind::SemiBold,
            Color::rgb(0x6B, 0x72, 0x80),
            TextAlign::Left,
            false,
            false,
        );
        y += 16.0;

        let (has_claude, loc_ver, lat_ver, chg_items) = p.online.claude_versions();
        let (c_txt, c_col, c_tip, c_act) = if let Some(ref loc) = loc_ver {
            if let Some(ref lat) = lat_ver.as_ref().filter(|l| is_newer_version(l, loc)) {
                let mut lines = vec![tr_fmt(lang, "What's new since {0}", &[loc]), String::new()];
                match chg_items {
                    None => lines.push(tr(lang, "Loading what's new...").to_string()),
                    Some(ref items) if items.is_empty() => {
                        lines.push(tr(lang, "No changelog entries yet.").to_string())
                    }
                    Some(ref items) => {
                        for it in items.iter().take(20) {
                            lines.push(format!("• {}", it));
                        }
                        if items.len() > 20 {
                            lines.push(tr_fmt(lang, "...and {0} more", &[&(items.len() - 20).to_string()]));
                        }
                    }
                }
                lines.push(String::new());
                lines.push(tr(lang, "Click to run claude update").to_string());
                (
                    tr_fmt(lang, "Claude Code {0} → {1} · click to update", &[loc, lat]),
                    Color::rgb(0xFB, 0xBF, 0x24),
                    lines.join("\n"),
                    "card:claude_update".to_string(),
                )
            } else {
                let txt = if lat_ver.is_some() {
                    tr_fmt(lang, "Claude Code {0} (up to date)", &[loc])
                } else {
                    format!("Claude Code {}", loc)
                };
                (
                    txt,
                    Color::rgb(0x8B, 0x8B, 0x94),
                    tr(lang, "Click to open the Claude Code changelog").to_string(),
                    format!("card:url:{}", crate::online::CLAUDE_CHANGELOG_PAGE),
                )
            }
        } else {
            let txt = if has_claude {
                tr(lang, "Claude Code: checking version...").to_string()
            } else {
                tr(lang, "Claude Code: not installed").to_string()
            };
            (txt, Color::rgb(0x8B, 0x8B, 0x94), String::new(), "card:drag".to_string())
        };

        let cv_rect = RectF::new(x0, y, CARD_CONTENT_W, 14.0);
        cv.draw_text(
            &c_txt,
            cv_rect,
            10.0,
            FontWeightKind::Regular,
            c_col,
            TextAlign::Left,
            true,
            false,
        );
        cv.hit(cv_rect, c_act.clone(), c_tip, c_act != "card:drag");
        y += 16.0;

        let rel_opt = p.online.widget_release();
        let (w_txt, w_col, w_tip, w_url) = if let Some(ref rel) =
            rel_opt.as_ref().filter(|r| cfg.check_widget_updates && is_newer_version(&r.ver, WIDGET_VERSION))
        {
            let mut lines = vec![tr_fmt(lang, "What's new in {0}", &[&rel.ver]), String::new()];
            for n in rel.notes.iter().take(15) {
                lines.push(n.clone());
            }
            lines.push(String::new());
            lines.push(
                tr(
                    lang,
                    if p.online.is_git_copy() {
                        "This is a git copy: click to open the release page"
                    } else if rel.exe_url.is_none() {
                        "Click to open the releases page"
                    } else {
                        "Click to download and install it; your settings stay"
                    },
                )
                .to_string(),
            );
            let txt = match p.online.widget_update_state() {
                crate::online::WidgetUpdateState::Downloading(v) | crate::online::WidgetUpdateState::Ready(v, _) => {
                    tr_fmt(lang, "Downloading AI Usage Widget {0}...", &[&v])
                }
                crate::online::WidgetUpdateState::Failed(v, e) => {
                    tr_fmt(lang, "AI Usage Widget {0}: {1} - click to retry", &[&v, &e])
                }
                crate::online::WidgetUpdateState::Idle => tr_fmt(
                    lang,
                    "AI Usage Widget {0} is out (you have {1}) - click to update",
                    &[&rel.ver, WIDGET_VERSION],
                ),
            };
            (txt, Color::rgb(0xFB, 0xBF, 0x24), lines.join("\n"), String::new())
        } else {
            let txt = if rel_opt.is_some() {
                tr_fmt(lang, "AI Usage Widget {0} (up to date)", &[WIDGET_VERSION])
            } else {
                format!("AI Usage Widget {} (Rust)", WIDGET_VERSION)
            };
            (
                txt,
                Color::rgb(0x8B, 0x8B, 0x94),
                tr(lang, "Click to open the releases page").to_string(),
                format!("https://github.com/{}/releases", cfg.rust_update_repo),
            )
        };
        let wv_rect = RectF::new(x0, y, CARD_CONTENT_W, 14.0);
        cv.draw_text(
            &w_txt,
            wv_rect,
            10.0,
            FontWeightKind::Regular,
            w_col,
            TextAlign::Left,
            true,
            false,
        );
        let w_act = if w_url.is_empty() { "card:widget_update".to_string() } else { format!("card:url:{}", w_url) };
        cv.hit(wv_rect, w_act, w_tip, true);
        y += 22.0;

        // Idle Peek List
        cv.draw_text(
            tr(lang, "IDLE APPS (HIDDEN FROM PILL)"),
            RectF::new(x0, y, CARD_CONTENT_W, 13.0),
            9.0,
            FontWeightKind::SemiBold,
            Color::rgb(0x6B, 0x72, 0x80),
            TextAlign::Left,
            false,
            false,
        );
        y += 17.0;

        if p.idle_list.is_empty() {
            cv.draw_text(
                tr(lang, "All enabled apps are currently active!"),
                RectF::new(x0, y, CARD_CONTENT_W, 14.0),
                9.5,
                FontWeightKind::Regular,
                Color::rgb(0x71, 0x71, 0x7A),
                TextAlign::Left,
                true,
                false,
            );
            y += 16.0;
        } else {
            for idl in p.idle_list {
                let ir = RectF::new(x0, y, CARD_CONTENT_W, 15.0);
                let left_txt = tr_fmt(lang, "{0} · {1} (click to peek)", &[&idl.short, &idl.model_badge]);
                let right_txt = format!("{}{}", idl.display_num, idl.display_unit);
                cv.draw_text(
                    &left_txt,
                    RectF::new(x0, y, CARD_CONTENT_W - 60.0, 15.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x9C, 0xA3, 0xAF),
                    TextAlign::Left,
                    true,
                    false,
                );
                cv.draw_text_ex(
                    &right_txt,
                    true,
                    RectF::new(x0 + CARD_CONTENT_W - 58.0, y, 58.0, 15.0),
                    9.5,
                    FontWeightKind::Regular,
                    Color::rgb(0x9C, 0xA3, 0xAF),
                    TextAlign::Right,
                    true,
                    false,
                );
                cv.hit(ir, format!("card:peek:{}", idl.id), "", true);
                y += 16.0;
            }
        }
        y += 4.0;
    }

    // 11. Footer
    y += 7.0;
    let acct_opt = p.online.account();
    let (foot_left, foot_col) = if cur.id == "claude" && cfg.show_account && acct_opt.is_some() {
        let acct = acct_opt.unwrap();
        if acct.logged_in {
            (
                format!("{} · {}", acct.plan, acct.email),
                Color::rgb(0x71, 0x71, 0x7A),
            )
        } else {
            (
                tr(lang, "Claude: not logged in - run claude /login").to_string(),
                Color::rgb(0xF8, 0x71, 0x71),
            )
        }
    } else if !p.active_list.is_empty() {
        (
            tr_fmt(
                lang,
                "{0} active · skin: {1}",
                &[&p.active_list.len().to_string(), &p.skin.id],
            ),
            Color::rgb(0x71, 0x71, 0x7A),
        )
    } else {
        (
            tr_fmt(lang, "all idle · skin: {0}", &[&p.skin.id]),
            Color::rgb(0x71, 0x71, 0x7A),
        )
    };

    cv.draw_text(
        &foot_left,
        RectF::new(x0, y, CARD_CONTENT_W - 58.0, 13.0),
        9.0,
        FontWeightKind::Regular,
        foot_col,
        TextAlign::Left,
        true,
        false,
    );
    let stamp = Local::now().format("%H:%M:%S").to_string();
    cv.draw_text_ex(
        &stamp,
        true,
        RectF::new(x0 + CARD_CONTENT_W - 56.0, y, 56.0, 13.0),
        9.0,
        FontWeightKind::Regular,
        Color::rgb(0x52, 0x52, 0x5B),
        TextAlign::Right,
        true,
        false,
    );

    // A theme's secret plays above the content
    if let Some(sc) = p.sky_out.scene.as_ref().filter(|s| !s.top.is_empty()) {
        let card_r = RectF::new(CARD_OUTER_MARGIN, CARD_OUTER_MARGIN, CARD_BORDER_W, layout.dip_h - CARD_OUTER_MARGIN * 2.0);
        cv.push_clip(card_r);
        // The secret's own box stays readable while the card underneath goes haywire
        let hay = std::mem::replace(&mut cv.haywire, 0.0);
        draw_scene_ops(cv, &sc.top, card_r.x, card_r.y);
        cv.haywire = hay;
        cv.pop_clip();
    }

    if let Some((ref tip, mx, my)) = p.hover_tip {
        cv.draw_tooltip_overlay(tip, mx, my);
    }
}

/// Draws an animated theme's layer (see scenes.rs) at an offset.
pub fn draw_scene_ops(cv: &mut Canvas<'_>, ops: &[crate::scenes::Op], ox: f32, oy: f32) {
    use crate::scenes::Op;
    for op in ops {
        match op {
            Op::Rect(x, y, w, h, c) => cv.fill_rect(ox + x, oy + y, *w, *h, *c),
            Op::Glow(cx, cy, rx, ry, c) => cv.fill_glow_ellipse(ox + cx, oy + cy, *rx, *ry, *c),
            Op::Poly(pts, c) => cv.fill_polygon(pts, ox, oy, *c),
            Op::Ring(cx, cy, r, c) => cv.stroke_circle(ox + cx, oy + cy, *r, 1.0, *c),
            Op::Line(x1, y1, x2, y2, th, c) => cv.draw_line(ox + x1, oy + y1, ox + x2, oy + y2, *th, *c),
            Op::Text(s, x, y, w, size, c, mono) => {
                let (_, th) = cv.engine.measure_text(s, *mono, *size, FontWeightKind::Bold, *w, true);
                cv.draw_text_ex(s, *mono, RectF::new(ox + x, oy + y, *w, th.max(*size + 4.0)), *size, FontWeightKind::Bold, *c, TextAlign::Left, false, true);
            }
        }
    }
}
