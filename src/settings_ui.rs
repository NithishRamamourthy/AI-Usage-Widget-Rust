// Custom Dark Direct2D Settings Window (6 Tabs: Look, Window, Pets, Apps, Claude Code, Clawd).
// Includes interactive 27-skin pixel preview cards (arms raise on hover!), custom #RRGGBB
// text input, mouse-wheel scrolling, and surgical `~/.claude/settings.json` editing.

use std::path::Path;

use serde_json::Value;

use crate::claude_settings::{
    claude_settings_path, get_claude_setting, load_claude_settings, set_claude_settings,
    CcControlKind, CLAUDE_CODE_ITEMS,
};
use crate::config::{user_home_dir, Config};
use crate::i18n::{tr, tr_fmt, LANGUAGES};
use crate::mascot::{render_mascot_frame, MascotFrame};
use crate::providers::APP_ORDER;
use crate::render::{Canvas, FontWeightKind, RectF, TextAlign};
use crate::skins::skins_for_app;
use crate::theme::{parse_hex_or, Color};
use crate::win32::open_url_or_path;

pub const SETTINGS_DIP_W: f32 = 468.0;
pub const SETTINGS_DIP_H: f32 = 548.0;

const TABS: &[(&str, &str)] = &[
    ("look", "Look"),
    ("window", "Window"),
    ("pets", "Pets"),
    ("apps", "Apps"),
    ("claude_code", "Claude Code"),
    ("clawd", "Clawd"),
];

const ACCENT_PRESETS: &[(&str, &str)] = &[
    ("", "Theme default"),
    ("#F472B6", "Pink"),
    ("#38BDF8", "Sky blue"),
    ("#34D399", "Mint"),
    ("#FBBF24", "Amber"),
    ("#A78BFA", "Violet"),
    ("#FB7185", "Coral"),
];

pub struct SettingsUiState {
    pub open: bool,
    pub tab: &'static str,
    pub selected_app: String,
    pub scroll_y: f32,
    pub max_scroll: f32,
    pub editing_custom_hex: bool,
    pub custom_hex_buf: String,
    pub hovered_id: String,
}

impl SettingsUiState {
    pub fn new() -> Self {
        Self {
            open: false,
            tab: "look",
            selected_app: "claude".to_string(),
            scroll_y: 0.0,
            max_scroll: 0.0,
            editing_custom_hex: false,
            custom_hex_buf: String::new(),
            hovered_id: String::new(),
        }
    }

    pub fn open_with(&mut self, cfg: &Config, focused_app: &str) {
        self.open = true;
        self.selected_app = focused_app.to_string();
        self.custom_hex_buf = cfg.accent.clone();
        self.editing_custom_hex = false;
    }

    pub fn scroll(&mut self, delta_y: f32) {
        self.scroll_y = (self.scroll_y - delta_y).clamp(0.0, self.max_scroll.max(0.0));
    }

    pub fn on_char(&mut self, ch: char, cfg: &mut Config) -> bool {
        if !self.editing_custom_hex {
            return false;
        }
        if ch == '\x08' {
            self.custom_hex_buf.pop();
        } else if ch == '\r' || ch == '\n' || ch == '\x1b' {
            self.editing_custom_hex = false;
        } else if (ch == '#' || ch.is_ascii_hexdigit()) && self.custom_hex_buf.len() < 9 {
            self.custom_hex_buf.push(ch.to_ascii_uppercase());
        }
        let cleaned = self.custom_hex_buf.trim().trim_start_matches('#');
        if cleaned.len() == 6 && cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
            cfg.accent = format!("#{}", cleaned);
        }
        true
    }

    /// Handles a click on a `set:*` hit-region. Returns `(config_changed, close_requested, scan_pc_requested)`.
    pub fn handle_click(&mut self, id: &str, cfg: &mut Config, root_dir: &Path) -> (bool, bool, bool) {
        self.editing_custom_hex = false;
        if id == "set:close" || id == "set:save" {
            self.open = false;
            return (id == "set:save", true, false);
        }
        if id == "set:github_orig" {
            open_url_or_path("https://github.com/Enhed/clawd-usage-winwidget");
            return (false, false, false);
        }
        if id == "set:open_skins" {
            open_url_or_path(&root_dir.join("skins").to_string_lossy());
            return (false, false, false);
        }
        if id == "set:open_clawd" {
            let home = if cfg.clawd_home.trim().is_empty() {
                user_home_dir().join("Clawd")
            } else {
                std::path::PathBuf::from(&cfg.clawd_home)
            };
            let _ = std::fs::create_dir_all(&home);
            open_url_or_path(&home.to_string_lossy());
            return (false, false, false);
        }
        if id == "set:open_cc_json" {
            open_url_or_path(&claude_settings_path().to_string_lossy());
            return (false, false, false);
        }
        if id == "set:scan_pc" {
            return (false, false, true);
        }
        if id == "set:hex_input" {
            self.editing_custom_hex = true;
            if self.custom_hex_buf.is_empty() {
                self.custom_hex_buf = "#".to_string();
            }
            return (false, false, false);
        }

        if let Some(tab_id) = id.strip_prefix("set:tab:") {
            for &(tid, _) in TABS {
                if tid == tab_id {
                    self.tab = tid;
                    self.scroll_y = 0.0;
                    break;
                }
            }
            return (false, false, false);
        }

        // Look tab controls
        if let Some(lang) = id.strip_prefix("set:lang:") {
            cfg.language = lang.to_string();
            return (true, false, false);
        }
        if let Some(ps) = id.strip_prefix("set:pill_style:") {
            cfg.pill_style = ps.to_string();
            return (true, false, false);
        }
        if let Some(th) = id.strip_prefix("set:theme:") {
            cfg.theme = th.to_string();
            return (true, false, false);
        }
        if let Some(sm) = id.strip_prefix("set:sky_mode:") {
            cfg.sky_mode = sm.to_string();
            return (true, false, false);
        }
        if let Some(ac) = id.strip_prefix("set:accent:") {
            cfg.accent = ac.to_string();
            self.custom_hex_buf = cfg.accent.clone();
            return (true, false, false);
        }
        if let Some(sc) = id.strip_prefix("set:scale:") {
            if let Ok(v) = sc.parse::<f64>() {
                cfg.window_scale = v.clamp(0.8, 1.5);
                return (true, false, false);
            }
        }

        // Window tab controls
        if let Some(op) = id.strip_prefix("set:opacity:") {
            if let Ok(v) = op.parse::<f64>() {
                cfg.opacity = v.clamp(0.45, 1.0);
                return (true, false, false);
            }
        }
        if let Some(flag) = id.strip_prefix("set:bool:") {
            match flag {
                "topmost" => cfg.topmost = !cfg.topmost,
                "autoHideFlyout" => cfg.auto_hide_flyout = !cfg.auto_hide_flyout,
                "showMascot" => cfg.show_mascot = !cfg.show_mascot,
                "showSky" => cfg.show_sky = !cfg.show_sky,
                "showSessions" => cfg.show_sessions = !cfg.show_sessions,
                "showStats" => cfg.show_stats = !cfg.show_stats,
                "showHistory" => cfg.show_history = !cfg.show_history,
                "showStatus" => cfg.show_status = !cfg.show_status,
                "showAccount" => cfg.show_account = !cfg.show_account,
                "pillShowWeekly" => cfg.pill_show_weekly = !cfg.pill_show_weekly,
                "trayResetClock" => cfg.tray_reset_clock = !cfg.tray_reset_clock,
                "notifyOnLimits" => cfg.notify_on_limits = !cfg.notify_on_limits,
                "checkWidgetUpdates" => cfg.check_widget_updates = !cfg.check_widget_updates,
                "mascotsRestWhenIdle" => cfg.mascots_rest_when_idle = !cfg.mascots_rest_when_idle,
                "showChat" => cfg.show_chat = !cfg.show_chat,
                "showReminders" => cfg.show_reminders = !cfg.show_reminders,
                "showTasks" => cfg.show_tasks = !cfg.show_tasks,
                "showActions" => cfg.show_actions = !cfg.show_actions,
                "showLists" => cfg.show_lists = !cfg.show_lists,
                "showAdvisor" => cfg.show_advisor = !cfg.show_advisor,
                "chatCompact" => cfg.chat_compact = !cfg.chat_compact,
                "chatBypass" => cfg.chat_bypass = !cfg.chat_bypass,
                "chatAutoRun" => cfg.chat_auto_run = !cfg.chat_auto_run,
                "clawdSession" => cfg.clawd_session = !cfg.clawd_session,
                _ => return (false, false, false),
            }
            return (true, false, false);
        }
        if let Some(ah) = id.strip_prefix("set:autohide:") {
            cfg.pill_auto_hide = ah.to_string();
            return (true, false, false);
        }
        if let Some(ib) = id.strip_prefix("set:idle:") {
            cfg.idle_behavior = ib.to_string();
            return (true, false, false);
        }
        if let Some(po) = id.strip_prefix("set:pet_order:") {
            cfg.pet_order = po.to_string();
            return (true, false, false);
        }
        if let Some(cm) = id.strip_prefix("set:chat_model:") {
            cfg.chat_model = cm.to_string();
            return (true, false, false);
        }

        // Apps tab controls
        if let Some(aid) = id.strip_prefix("set:app_sel:") {
            self.selected_app = aid.to_string();
            return (false, false, false);
        }
        if id == "set:app_enabled" {
            let cur_en = cfg.app(&self.selected_app).enabled;
            cfg.app_mut(&self.selected_app).enabled = !cur_en;
            return (true, false, false);
        }
        if let Some(sk_id) = id.strip_prefix("set:app_skin:") {
            cfg.app_mut(&self.selected_app).skin = sk_id.to_string();
            return (true, false, false);
        }
        if let Some(sc_id) = id.strip_prefix("set:app_scene:") {
            cfg.app_mut(&self.selected_app).scene = sc_id.to_string();
            return (true, false, false);
        }
        if let Some(mm) = id.strip_prefix("set:app_metric:") {
            cfg.app_mut(&self.selected_app).main_metric = mm.to_string();
            return (true, false, false);
        }

        // Claude Code tab controls (`~/.claude/settings.json`)
        if let Some(cc_key) = id.strip_prefix("set:cc_toggle:") {
            let doc = load_claude_settings();
            if let Some(CcControlKind::Toggle { default_val, .. }) = CLAUDE_CODE_ITEMS.iter().find(|it| {
                matches!(it, CcControlKind::Toggle { key, .. } if *key == cc_key)
            }) {
                let cur = get_claude_setting(&doc, cc_key)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(*default_val);
                let _ = set_claude_settings(&[(cc_key, Some(Value::Bool(!cur)))]);
            }
            return (false, false, false);
        }
        if id == "set:cc_attr" {
            let doc = load_claude_settings();
            let cur_off = get_claude_setting(&doc, "attribution.commit")
                .and_then(|v| v.as_str().map(|s| s.is_empty()))
                .unwrap_or(false);
            if cur_off {
                let _ = set_claude_settings(&[("attribution.commit", None), ("attribution.pr", None)]);
            } else {
                let _ = set_claude_settings(&[
                    ("attribution.commit", Some(Value::String(String::new()))),
                    ("attribution.pr", Some(Value::String(String::new()))),
                ]);
            }
            return (false, false, false);
        }
        if let Some(rest) = id.strip_prefix("set:cc_choice:") {
            if let Some((cc_key, val)) = rest.split_once('=') {
                let v_opt = if val.is_empty() {
                    None
                } else {
                    Some(Value::String(val.to_string()))
                };
                let _ = set_claude_settings(&[(cc_key, v_opt)]);
            }
            return (false, false, false);
        }
        if let Some(rest) = id.strip_prefix("set:cc_days:") {
            if let Some((cc_key, val_s)) = rest.split_once('=') {
                if let Ok(days) = val_s.parse::<i64>() {
                    let _ = set_claude_settings(&[(cc_key, Some(Value::Number(days.into())))]);
                }
            }
            return (false, false, false);
        }

        (false, false, false)
    }

    pub fn draw(
        &mut self,
        cv: &mut Canvas<'_>,
        cfg: &Config,
        root_dir: &Path,
        hover_tip: Option<(String, f32, f32)>,
    ) {
        let lang = &cfg.language;
        let outer = RectF::new(6.0, 6.0, SETTINGS_DIP_W - 12.0, SETTINGS_DIP_H - 12.0);

        // Drop shadow + dark dialog surface
        for (exp, dy, a) in [(5.0f32, 2.5f32, 26u8), (2.5, 1.5, 48)] {
            cv.fill_round_rect(
                RectF::new(outer.x - exp, outer.y - exp + dy, outer.w + exp * 2.0, outer.h + exp * 2.0),
                11.0 + exp,
                Color::argb(a, 0, 0, 0),
            );
        }
        cv.fill_round_rect(outer, 11.0, Color::rgb(0x18, 0x18, 0x1C));
        cv.stroke_round_rect(outer, 11.0, 1.0, Color::argb(0x33, 0xFF, 0xFF, 0xFF));

        // Title bar (draggable)
        let title_bar = RectF::new(outer.x, outer.y, outer.w, 38.0);
        cv.hit(title_bar, "set:drag", "", false);
        cv.draw_text(
            tr(lang, "CUSTOMIZE WIDGET & APPS"),
            RectF::new(outer.x + 16.0, outer.y, outer.w - 60.0, 38.0),
            10.5,
            FontWeightKind::Bold,
            Color::rgb(0xD4, 0xD4, 0xD8),
            TextAlign::Left,
            true,
            false,
        );
        let close_r = RectF::new(outer.x + outer.w - 34.0, outer.y + 7.0, 24.0, 24.0);
        cv.draw_text(
            "\u{2715}",
            close_r,
            11.0,
            FontWeightKind::Regular,
            Color::rgb(0x9C, 0xA3, 0xAF),
            TextAlign::Center,
            true,
            false,
        );
        cv.hit(close_r, "set:close", tr(lang, "Exit"), true);

        // Tab Strip
        let tab_y = outer.y + 38.0;
        let mut tx = outer.x + 12.0;
        for &(tid, tlabel) in TABS {
            let lbl = tr(lang, tlabel);
            let (lw, _) = cv
                .engine
                .measure_text(lbl, false, 10.5, FontWeightKind::SemiBold, 140.0, false);
            let tw = lw + 16.0;
            let tr_rect = RectF::new(tx, tab_y, tw, 26.0);
            let active = self.tab == tid;
            cv.fill_round_rect(
                tr_rect,
                6.0,
                if active {
                    Color::argb(0x28, 0xFF, 0xFF, 0xFF)
                } else {
                    Color::argb(0x0A, 0xFF, 0xFF, 0xFF)
                },
            );
            cv.draw_text(
                lbl,
                tr_rect,
                10.5,
                FontWeightKind::SemiBold,
                if active {
                    Color::WHITE
                } else {
                    Color::rgb(0x9C, 0xA3, 0xAF)
                },
                TextAlign::Center,
                true,
                false,
            );
            cv.hit(tr_rect, format!("set:tab:{}", tid), "", true);
            tx += tw + 5.0;
        }
        cv.fill_rect(outer.x + 12.0, tab_y + 30.0, outer.w - 24.0, 1.0, Color::argb(0x1A, 0xFF, 0xFF, 0xFF));

        // Scrollable Body Viewport
        let body_top = tab_y + 36.0;
        let footer_top = outer.y + outer.h - 44.0;
        let body_h = footer_top - body_top - 4.0;
        let body_rect = RectF::new(outer.x + 14.0, body_top, outer.w - 28.0, body_h);

        cv.push_clip(body_rect);
        let mut cy = body_rect.y - self.scroll_y;
        let x0 = body_rect.x;
        let cw = body_rect.w - 8.0;

        match self.tab {
            "look" => {
                draw_section(cv, x0, &mut cy, cw, tr(lang, "LANGUAGE"));
                let lang_opts: Vec<(&str, &str)> = LANGUAGES.to_vec();
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &lang_opts,
                    &cfg.language,
                    "set:lang:",
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "TASKBAR PILL STYLE"));
                let pill_opts = [
                    ("terrarium", tr(lang, "Mini Mascot Terrarium (#5)")),
                    ("mascot-bars", tr(lang, "Mini Mascots + Dual Bars (#1)")),
                    ("rings", tr(lang, "Concentric Dual Rings (#3)")),
                    ("capsules", tr(lang, "Frosted Glow Capsules (#4)")),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &pill_opts,
                    &cfg.pill_style,
                    "set:pill_style:",
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "THEME"));
                let theme_opts = [
                    ("auto", tr(lang, "Per-app colours")),
                    ("season", tr(lang, "By season")),
                    ("classic", tr(lang, "Classic")),
                    ("oled", tr(lang, "OLED black")),
                    ("midnight", tr(lang, "Midnight")),
                    ("mocha", tr(lang, "Mocha")),
                    ("forest", tr(lang, "Forest")),
                    ("space", tr(lang, "Space")),
                    ("ocean", tr(lang, "Ocean")),
                    ("halloween", tr(lang, "Halloween")),
                    ("christmas", tr(lang, "Christmas")),
                    ("cyberpunk", tr(lang, "Cyberpunk")),
                ];
                draw_pills(cv, x0, &mut cy, cw, body_rect, &theme_opts, &cfg.theme, "set:theme:");
                draw_hint(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    tr(
                        lang,
                        "Halloween, Christmas, Cyberpunk, Space and Ocean are animated. By season: Halloween in Sep-Oct, Christmas Nov-14 Jan.",
                    ),
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "SKY"));
                let sky_opts = [
                    ("real", tr(lang, "Real sky and live weather")),
                    ("app", tr(lang, "Each app's own sky")),
                ];
                draw_pills(cv, x0, &mut cy, cw, body_rect, &sky_opts, &cfg.sky_mode, "set:sky_mode:");
                draw_hint(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    tr(
                        lang,
                        "Real sky follows your sunrise, sunset, moon phase and live weather (hover the sky for details). Each app can override it on the Apps tab.",
                    ),
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "ACCENT COLOUR"));
                let acc_opts: Vec<(&str, &str)> = ACCENT_PRESETS
                    .iter()
                    .map(|&(hex, lbl)| (hex, tr(lang, lbl)))
                    .collect();
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &acc_opts,
                    &cfg.accent,
                    "set:accent:",
                );

                // Custom #RRGGBB box
                let hex_r = RectF::new(x0, cy, 130.0, 24.0);
                cv.fill_round_rect(hex_r, 5.0, Color::rgb(0x10, 0x10, 0x14));
                cv.stroke_round_rect(
                    hex_r,
                    5.0,
                    1.0,
                    if self.editing_custom_hex {
                        Color::rgb(0x60, 0xA5, 0xFA)
                    } else {
                        Color::argb(0x2E, 0xFF, 0xFF, 0xFF)
                    },
                );
                let shown_hex = if self.editing_custom_hex {
                    format!("{}|", self.custom_hex_buf)
                } else if !cfg.accent.is_empty() {
                    cfg.accent.clone()
                } else {
                    "#RRGGBB".to_string()
                };
                cv.draw_text_ex(
                    &shown_hex,
                    true,
                    RectF::new(hex_r.x + 8.0, hex_r.y, hex_r.w - 32.0, hex_r.h),
                    10.5,
                    FontWeightKind::Regular,
                    if cfg.accent.is_empty() && !self.editing_custom_hex {
                        Color::rgb(0x6B, 0x72, 0x80)
                    } else {
                        Color::WHITE
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
                if !cfg.accent.is_empty() {
                    let sw = parse_hex_or(&cfg.accent, Color::rgb(0x60, 0xA5, 0xFA));
                    cv.fill_round_rect(RectF::new(hex_r.x + hex_r.w - 20.0, hex_r.y + 5.0, 14.0, 14.0), 3.0, sw);
                }
                if rect_in_view(hex_r, body_rect) {
                    cv.hit(hex_r, "set:hex_input", tr(lang, "Your own colour as #RRGGBB"), true);
                }
                cy += 30.0;

                draw_section(cv, x0, &mut cy, cw, tr(lang, "WINDOW SCALE"));
                let scale_cur = format!("{:.1}", cfg.window_scale);
                let scale_opts = [
                    ("0.9", "90%"),
                    ("1.0", "100%"),
                    ("1.1", "110%"),
                    ("1.2", "120%"),
                    ("1.3", "130%"),
                ];
                draw_pills(cv, x0, &mut cy, cw, body_rect, &scale_opts, &scale_cur, "set:scale:");
            }
            "window" => {
                draw_section(cv, x0, &mut cy, cw, tr(lang, "CARD WINDOW"));
                let op_cur = format!("{:.2}", cfg.opacity);
                let op_opts = [
                    ("0.65", "65%"),
                    ("0.80", "80%"),
                    ("0.90", "90%"),
                    ("0.95", "95%"),
                    ("1.00", "100%"),
                ];
                draw_pills(cv, x0, &mut cy, cw, body_rect, &op_opts, &op_cur, "set:opacity:");

                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.topmost,
                    tr(lang, "Keep the card above other windows"),
                    "set:bool:topmost",
                    "",
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.auto_hide_flyout,
                    tr(lang, "Hide card when I click outside it"),
                    "set:bool:autoHideFlyout",
                    "",
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "SHOW ON THE CARD"));
                for &(val, lbl, id) in &[
                    (cfg.show_mascot, "Pet", "set:bool:showMascot"),
                    (cfg.show_sky, "Sky behind the pet", "set:bool:showSky"),
                    (cfg.show_sessions, "Sessions line", "set:bool:showSessions"),
                    (cfg.show_stats, "24h / 7d stats in the details", "set:bool:showStats"),
                    (
                        cfg.show_history,
                        "7-day chart and top projects in the details",
                        "set:bool:showHistory",
                    ),
                    (cfg.show_status, "Service status (Claude, Codex)", "set:bool:showStatus"),
                    (cfg.show_account, "Claude plan and account", "set:bool:showAccount"),
                ] {
                    draw_checkbox(cv, x0, &mut cy, cw, body_rect, val, tr(lang, lbl), id, "");
                }

                draw_section(cv, x0, &mut cy, cw, tr(lang, "TASKBAR PILL"));
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.pill_show_weekly,
                    tr(lang, "5-hour + weekly"),
                    "set:bool:pillShowWeekly",
                    "",
                );
                let ah_opts = [
                    ("follow", tr(lang, "Hide with taskbar")),
                    ("float", tr(lang, "Always visible")),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &ah_opts,
                    &cfg.pill_auto_hide,
                    "set:autohide:",
                );
                let idle_opts = [
                    ("dot", tr(lang, "Show a small dot")),
                    ("hide", tr(lang, "Hide the pill")),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &idle_opts,
                    &cfg.idle_behavior,
                    "set:idle:",
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "TRAY & ALERTS"));
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.tray_reset_clock,
                    tr(lang, "as clock times"),
                    "set:bool:trayResetClock",
                    "",
                );
                let lim_lbl = tr_fmt(
                    lang,
                    "Notify me at {0}% and {1}% of a real limit",
                    &[
                        &format!("{:.0}", cfg.warn_percent),
                        &format!("{:.0}", cfg.crit_percent),
                    ],
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.notify_on_limits,
                    &lim_lbl,
                    "set:bool:notifyOnLimits",
                    "",
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.check_widget_updates,
                    tr(lang, "Tell me when a new widget version is out"),
                    "set:bool:checkWidgetUpdates",
                    "",
                );
            }
            "pets" => {
                draw_section(cv, x0, &mut cy, cw, tr(lang, "Pets"));
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.mascots_rest_when_idle,
                    tr(lang, "Pets move only while their app is busy"),
                    "set:bool:mascotsRestWhenIdle",
                    "",
                );
                draw_hint(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    tr(
                        lang,
                        "Untick to let every pet walk around all the time. Petting always works.",
                    ),
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "Petting plays"));
                let po_opts = [
                    ("cycle", tr(lang, "Animations in order")),
                    ("random", tr(lang, "A random animation")),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &po_opts,
                    &cfg.pet_order,
                    "set:pet_order:",
                );
                draw_hint(cv, x0, &mut cy, cw, tr(lang, "Each app's skin is set on the Apps tab."));
            }
            "apps" => {
                draw_section(cv, x0, &mut cy, cw, tr(lang, "APP"));
                let app_opts = [
                    ("claude", "Claude"),
                    ("codex", "Codex"),
                    ("antigravity", "Antigravity"),
                    ("openchamber", "OpenChamber"),
                ];
                let sel_app = self.selected_app.clone();
                draw_pills(cv, x0, &mut cy, cw, body_rect, &app_opts, &sel_app, "set:app_sel:");

                let app_cfg = cfg.app(&sel_app);
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    app_cfg.enabled,
                    tr(lang, "Track this app when active"),
                    "set:app_enabled",
                    "",
                );

                draw_section(cv, x0, &mut cy, cw, tr(lang, "SKY SCENE"));
                let sc_opts = [
                    ("auto", tr(lang, "Like the Sky setting")),
                    ("real", tr(lang, "Real sky and weather")),
                    ("starry", tr(lang, "Starry night")),
                    ("matrix", tr(lang, "Matrix rain")),
                    ("nebula", tr(lang, "Nebula")),
                    ("forge", tr(lang, "Forge embers")),
                    ("ocean", tr(lang, "Deep sea")),
                    ("cyberpunk", tr(lang, "Neon horizon")),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &sc_opts,
                    &app_cfg.scene,
                    "set:app_scene:",
                );

                if sel_app == "claude" || sel_app == "antigravity" {
                    draw_section(cv, x0, &mut cy, cw, tr(lang, "Headline number"));
                    let mm_opts = [
                        ("session", tr(lang, "Session (5h limit)")),
                        ("week", tr(lang, "Week (all models)")),
                    ];
                    draw_pills(
                        cv,
                        x0,
                        &mut cy,
                        cw,
                        body_rect,
                        &mm_opts,
                        &app_cfg.main_metric,
                        "set:app_metric:",
                    );
                }

                draw_section(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    tr(lang, "PET SKIN  ·  hover to preview, click to pick"),
                );

                let skins = skins_for_app(root_dir, cfg, &sel_app);
                let cols = 4usize;
                let card_w = (cw - (cols as f32 - 1.0) * 8.0) / cols as f32;
                let card_h = 62.0;
                for (idx, (_, sk)) in skins.iter().enumerate() {
                    let col_i = idx % cols;
                    let row_i = idx / cols;
                    let sx = x0 + col_i as f32 * (card_w + 8.0);
                    let sy = cy + row_i as f32 * (card_h + 8.0);
                    let sr = RectF::new(sx, sy, card_w, card_h);
                    let hit_id = format!("set:app_skin:{}", sk.id);
                    let is_sel = sk.id == app_cfg.skin;
                    let is_hov = self.hovered_id == hit_id;

                    if rect_in_view(sr, body_rect) {
                        cv.fill_round_rect(
                            sr,
                            7.0,
                            if is_sel {
                                Color::argb(0x28, 0x60, 0xA5, 0xFA)
                            } else if is_hov {
                                Color::argb(0x1E, 0xFF, 0xFF, 0xFF)
                            } else {
                                Color::argb(0x0E, 0xFF, 0xFF, 0xFF)
                            },
                        );
                        cv.stroke_round_rect(
                            sr,
                            7.0,
                            if is_sel { 1.5 } else { 1.0 },
                            if is_sel {
                                Color::rgb(0x60, 0xA5, 0xFA)
                            } else {
                                Color::argb(0x22, 0xFF, 0xFF, 0xFF)
                            },
                        );

                        // Live pixel mascot preview (raises arms when hovered!)
                        let mf = MascotFrame {
                            arms: if is_hov { "up" } else { "down" },
                            eyes: if is_hov { "happy" } else { "open" },
                            ..MascotFrame::default()
                        };
                        let spr = render_mascot_frame(&sel_app, &mf, sk, 0, 1.65, 1.8);
                        let px_x = sx + (card_w - 18.0 * 1.65) * 0.5;
                        let px_y = sy + 9.0;
                        cv.fill_pixel_rects(px_x, px_y, &spr.body.1, spr.body.0);
                        cv.fill_pixel_rects(px_x, px_y, &spr.visor.1, spr.visor.0);
                        cv.fill_pixel_rects(px_x, px_y, &spr.eyes.1, spr.eyes.0);
                        cv.fill_pixel_rects(px_x, px_y, &spr.accent.1, spr.accent.0);
                        for (lc, lr) in &spr.skin_layers {
                            cv.fill_pixel_rects(px_x, px_y, lr, *lc);
                        }

                        cv.draw_text(
                            &sk.name,
                            RectF::new(sx + 3.0, sy + card_h - 17.0, card_w - 6.0, 15.0),
                            9.0,
                            FontWeightKind::SemiBold,
                            if is_sel {
                                Color::WHITE
                            } else {
                                Color::rgb(0xA1, 0xA1, 0xAA)
                            },
                            TextAlign::Center,
                            true,
                            false,
                        );
                        cv.hit(sr, hit_id, "", true);
                    }
                }
                let rows_cnt = (skins.len() + cols - 1) / cols;
                cy += rows_cnt as f32 * (card_h + 8.0) + 6.0;

                let btn_sk = RectF::new(x0, cy, 150.0, 25.0);
                cv.fill_round_rect(btn_sk, 6.0, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
                cv.draw_text(
                    tr(lang, "Open skins/ folder"),
                    btn_sk,
                    10.0,
                    FontWeightKind::SemiBold,
                    Color::rgb(0xD4, 0xD4, 0xD8),
                    TextAlign::Center,
                    true,
                    false,
                );
                if rect_in_view(btn_sk, body_rect) {
                    cv.hit(btn_sk, "set:open_skins", "", true);
                }
                cy += 32.0;
            }
            "claude_code" => {
                let doc = load_claude_settings();
                let cc_path = claude_settings_path().to_string_lossy().to_string();
                draw_hint(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    &format!(
                        "Claude Code's own settings ({}). Shared by all sessions; backed up to settings.json.clawd-bak.",
                        cc_path
                    ),
                );
                if let Some(ref err) = doc.err {
                    draw_hint(
                        cv,
                        x0,
                        &mut cy,
                        cw,
                        &format!("settings.json parse error (read-only): {}", err),
                    );
                } else {
                    for item in CLAUDE_CODE_ITEMS {
                        match item {
                            CcControlKind::SectionHeader(h) => {
                                draw_section(cv, x0, &mut cy, cw, h);
                            }
                            CcControlKind::Toggle {
                                key,
                                label,
                                tip,
                                default_val,
                            } => {
                                let cur = get_claude_setting(&doc, key)
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(*default_val);
                                draw_checkbox(
                                    cv,
                                    x0,
                                    &mut cy,
                                    cw,
                                    body_rect,
                                    cur,
                                    label,
                                    &format!("set:cc_toggle:{}", key),
                                    tip,
                                );
                            }
                            CcControlKind::Attribution { label, tip } => {
                                let cur_off = get_claude_setting(&doc, "attribution.commit")
                                    .and_then(|v| v.as_str().map(|s| s.is_empty()))
                                    .unwrap_or(false);
                                draw_checkbox(
                                    cv,
                                    x0,
                                    &mut cy,
                                    cw,
                                    body_rect,
                                    !cur_off,
                                    label,
                                    "set:cc_attr",
                                    tip,
                                );
                            }
                            CcControlKind::Choice {
                                key,
                                label,
                                tip,
                                options,
                                default_val,
                            } => {
                                let lbl_r = RectF::new(x0, cy, cw, 15.0);
                                cv.draw_text(
                                    label,
                                    lbl_r,
                                    10.0,
                                    FontWeightKind::SemiBold,
                                    Color::rgb(0xD4, 0xD4, 0xD8),
                                    TextAlign::Left,
                                    false,
                                    false,
                                );
                                if !tip.is_empty() && rect_in_view(lbl_r, body_rect) {
                                    cv.hit(lbl_r, "set:noop", *tip, false);
                                }
                                cy += 17.0;
                                let cur = get_claude_setting(&doc, key)
                                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                                    .unwrap_or_else(|| (*default_val).to_string());
                                let prefix = format!("set:cc_choice:{}=", key);
                                draw_pills(cv, x0, &mut cy, cw, body_rect, options, &cur, &prefix);
                            }
                            CcControlKind::Days {
                                key,
                                label,
                                tip,
                                steps,
                                default_val,
                            } => {
                                let lbl_r = RectF::new(x0, cy, cw, 15.0);
                                cv.draw_text(
                                    label,
                                    lbl_r,
                                    10.0,
                                    FontWeightKind::SemiBold,
                                    Color::rgb(0xD4, 0xD4, 0xD8),
                                    TextAlign::Left,
                                    false,
                                    false,
                                );
                                if !tip.is_empty() && rect_in_view(lbl_r, body_rect) {
                                    cv.hit(lbl_r, "set:noop", *tip, false);
                                }
                                cy += 17.0;
                                let cur = get_claude_setting(&doc, key)
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(*default_val)
                                    .to_string();
                                let owned: Vec<(String, String)> =
                                    steps.iter().map(|d| (d.to_string(), format!("{} d", d))).collect();
                                let refs: Vec<(&str, &str)> =
                                    owned.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                                let prefix = format!("set:cc_days:{}=", key);
                                draw_pills(cv, x0, &mut cy, cw, body_rect, &refs, &cur, &prefix);
                            }
                        }
                    }
                }
                let btn_cc = RectF::new(x0, cy + 4.0, 170.0, 25.0);
                cv.fill_round_rect(btn_cc, 6.0, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
                cv.draw_text(
                    "Open settings.json",
                    btn_cc,
                    10.0,
                    FontWeightKind::SemiBold,
                    Color::rgb(0xD4, 0xD4, 0xD8),
                    TextAlign::Center,
                    true,
                    false,
                );
                if rect_in_view(btn_cc, body_rect) {
                    cv.hit(btn_cc, "set:open_cc_json", "", true);
                }
                cy += 34.0;
            }
            _ => {
                // Clawd tab
                draw_hint(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    tr(
                        lang,
                        "The icon left of the hearts opens Clawd's panel: chat, reminders, tasks, actions, lists and tips about this PC.",
                    ),
                );
                draw_section(cv, x0, &mut cy, cw, tr(lang, "PANEL TABS"));
                for &(val, lbl, id) in &[
                    (cfg.show_chat, "Chat with Clawd (uses your plan's limits)", "set:bool:showChat"),
                    (cfg.show_reminders, "Reminders", "set:bool:showReminders"),
                    (cfg.show_tasks, "Recurring tasks", "set:bool:showTasks"),
                    (cfg.show_actions, "Actions", "set:bool:showActions"),
                    (cfg.show_lists, "Lists", "set:bool:showLists"),
                ] {
                    draw_checkbox(cv, x0, &mut cy, cw, body_rect, val, tr(lang, lbl), id, "");
                }

                draw_section(cv, x0, &mut cy, cw, tr(lang, "TIPS"));
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.show_advisor,
                    tr(lang, "Tips about this PC (local, read-only)"),
                    "set:bool:showAdvisor",
                    "",
                );
                let scan_r = RectF::new(x0, cy, 195.0, 24.0);
                cv.fill_round_rect(scan_r, 6.0, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
                cv.draw_text(
                    tr(lang, "Look the computer over now"),
                    scan_r,
                    9.5,
                    FontWeightKind::SemiBold,
                    Color::rgb(0xD4, 0xD4, 0xD8),
                    TextAlign::Center,
                    true,
                    false,
                );
                if rect_in_view(scan_r, body_rect) {
                    cv.hit(scan_r, "set:scan_pc", "", true);
                }
                cy += 30.0;

                draw_section(cv, x0, &mut cy, cw, tr(lang, "CHAT"));
                let cm_opts = [
                    ("sonnet", "sonnet"),
                    ("opus", "opus"),
                    ("haiku", "haiku"),
                ];
                draw_pills(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    &cm_opts,
                    &cfg.chat_model,
                    "set:chat_model:",
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.chat_compact,
                    tr(lang, "Short replies and quick checks"),
                    "set:bool:chatCompact",
                    "",
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.chat_bypass,
                    tr(lang, "Full access"),
                    "set:bool:chatBypass",
                    "",
                );
                draw_checkbox(
                    cv,
                    x0,
                    &mut cy,
                    cw,
                    body_rect,
                    cfg.clawd_session,
                    tr(lang, "Clawd's own session (talk to him from your phone)"),
                    "set:bool:clawdSession",
                    "",
                );

                let home_btn = RectF::new(x0, cy + 4.0, 175.0, 24.0);
                cv.fill_round_rect(home_btn, 6.0, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
                cv.draw_text(
                    "Open Clawd's folder",
                    home_btn,
                    9.5,
                    FontWeightKind::SemiBold,
                    Color::rgb(0xD4, 0xD4, 0xD8),
                    TextAlign::Center,
                    true,
                    false,
                );
                if rect_in_view(home_btn, body_rect) {
                    cv.hit(home_btn, "set:open_clawd", "", true);
                }
                cy += 34.0;
            }
        }

        let content_total = (cy + self.scroll_y) - body_rect.y;
        self.max_scroll = (content_total - body_h).max(0.0);

        // Scrollbar thumb
        if self.max_scroll > 1.0 {
            let track_h = body_h;
            let thumb_h = (body_h * (body_h / content_total)).clamp(24.0, body_h);
            let thumb_y = body_rect.y + (self.scroll_y / self.max_scroll) * (track_h - thumb_h);
            cv.fill_round_rect(
                RectF::new(body_rect.x + body_rect.w - 4.0, thumb_y, 3.5, thumb_h),
                1.75,
                Color::argb(0x45, 0xFF, 0xFF, 0xFF),
            );
        }

        cv.pop_clip();

        // Footer bar
        cv.fill_rect(outer.x + 12.0, footer_top, outer.w - 24.0, 1.0, Color::argb(0x1A, 0xFF, 0xFF, 0xFF));
        let orig_rect = RectF::new(outer.x + 16.0, footer_top + 8.0, 260.0, 28.0);
        cv.draw_text(
            tr(lang, "Based on clawd-usage-winwidget (MIT)"),
            orig_rect,
            9.5,
            FontWeightKind::Regular,
            Color::rgb(0x71, 0x71, 0x7A),
            TextAlign::Left,
            true,
            false,
        );
        cv.hit(
            orig_rect,
            "set:github_orig",
            tr(lang, "Open the original project on GitHub"),
            true,
        );

        let save_btn = RectF::new(outer.x + outer.w - 118.0, footer_top + 8.0, 102.0, 28.0);
        cv.fill_round_rect(save_btn, 6.0, Color::rgb(0x3B, 0x82, 0xF6));
        cv.draw_text(
            tr(lang, "Apply & Save"),
            save_btn,
            10.5,
            FontWeightKind::SemiBold,
            Color::WHITE,
            TextAlign::Center,
            true,
            false,
        );
        cv.hit(save_btn, "set:save", "", true);

        if let Some((ref tip, mx, my)) = hover_tip {
            cv.draw_tooltip_overlay(tip, mx, my);
        }

        let _ = APP_ORDER;
    }
}

fn rect_in_view(r: RectF, view: RectF) -> bool {
    r.y + r.h > view.y && r.y < view.y + view.h
}

fn draw_section(cv: &mut Canvas<'_>, x0: f32, cy: &mut f32, cw: f32, title: &str) {
    *cy += 6.0;
    cv.draw_text(
        title,
        RectF::new(x0, *cy, cw, 14.0),
        9.0,
        FontWeightKind::Bold,
        Color::rgb(0x8B, 0x8B, 0x94),
        TextAlign::Left,
        false,
        false,
    );
    *cy += 17.0;
}

fn draw_hint(cv: &mut Canvas<'_>, x0: f32, cy: &mut f32, cw: f32, text: &str) {
    let (_, h) = cv
        .engine
        .measure_text(text, false, 9.5, FontWeightKind::Regular, cw, true);
    let h = h.max(13.0);
    cv.draw_text(
        text,
        RectF::new(x0, *cy, cw, h),
        9.5,
        FontWeightKind::Regular,
        Color::rgb(0x71, 0x71, 0x7A),
        TextAlign::Left,
        false,
        true,
    );
    *cy += h + 6.0;
}

#[allow(clippy::too_many_arguments)]
fn draw_pills(
    cv: &mut Canvas<'_>,
    x0: f32,
    cy: &mut f32,
    cw: f32,
    view: RectF,
    options: &[(&str, &str)],
    current: &str,
    id_prefix: &str,
) {
    let mut px = x0;
    let row_h = 23.0;
    for &(val, lbl) in options {
        let (tw, _) = cv
            .engine
            .measure_text(lbl, false, 10.0, FontWeightKind::SemiBold, cw, false);
        let bw = tw + 16.0;
        if px > x0 && px + bw > x0 + cw {
            px = x0;
            *cy += row_h + 5.0;
        }
        let r = RectF::new(px, *cy, bw, row_h);
        let active = current.eq_ignore_ascii_case(val);
        if rect_in_view(r, view) {
            cv.fill_round_rect(
                r,
                5.5,
                if active {
                    Color::argb(0x36, 0x60, 0xA5, 0xFA)
                } else {
                    Color::argb(0x12, 0xFF, 0xFF, 0xFF)
                },
            );
            cv.stroke_round_rect(
                r,
                5.5,
                1.0,
                if active {
                    Color::rgb(0x60, 0xA5, 0xFA)
                } else {
                    Color::argb(0x20, 0xFF, 0xFF, 0xFF)
                },
            );
            cv.draw_text(
                lbl,
                r,
                10.0,
                FontWeightKind::SemiBold,
                if active {
                    Color::WHITE
                } else {
                    Color::rgb(0xD4, 0xD4, 0xD8)
                },
                TextAlign::Center,
                true,
                false,
            );
            cv.hit(r, format!("{}{}", id_prefix, val), "", true);
        }
        px += bw + 6.0;
    }
    *cy += row_h + 7.0;
}

#[allow(clippy::too_many_arguments)]
fn draw_checkbox(
    cv: &mut Canvas<'_>,
    x0: f32,
    cy: &mut f32,
    cw: f32,
    view: RectF,
    checked: bool,
    label: &str,
    hit_id: &str,
    tooltip: &str,
) {
    let r = RectF::new(x0, *cy, cw, 21.0);
    if rect_in_view(r, view) {
        let box_r = RectF::new(x0, *cy + 3.0, 15.0, 15.0);
        cv.fill_round_rect(
            box_r,
            3.5,
            if checked {
                Color::rgb(0x3B, 0x82, 0xF6)
            } else {
                Color::argb(0x14, 0xFF, 0xFF, 0xFF)
            },
        );
        cv.stroke_round_rect(
            box_r,
            3.5,
            1.0,
            if checked {
                Color::rgb(0x60, 0xA5, 0xFA)
            } else {
                Color::argb(0x30, 0xFF, 0xFF, 0xFF)
            },
        );
        if checked {
            cv.draw_text(
                "\u{2713}",
                box_r,
                10.5,
                FontWeightKind::Bold,
                Color::WHITE,
                TextAlign::Center,
                true,
                false,
            );
        }
        cv.draw_text(
            label,
            RectF::new(x0 + 22.0, *cy, cw - 22.0, 21.0),
            10.0,
            FontWeightKind::Regular,
            Color::rgb(0xE4, 0xE4, 0xE7),
            TextAlign::Left,
            true,
            false,
        );
        cv.hit(r, hit_id, tooltip, true);
    }
    *cy += 23.0;
}

#[cfg(test)]
mod click_everything {
    use super::*;
    use crate::render::{D2DEngine, LayeredSurface};

    /// Opens Settings off-screen and clicks every control on every tab, for every app,
    /// at every scroll position, redrawing after each click. A panic anywhere fails it.
    #[test]
    fn every_control_on_every_tab() {
        let _lock = crate::claude_settings::TEST_CLAUDE_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Never touch the real ~/.claude/settings.json
        let cc = std::env::temp_dir().join(format!("aiw-settings-click-{}", std::process::id()));
        std::fs::create_dir_all(&cc).unwrap();
        // AIW_TEST_REAL_CC: a copy of a real settings.json to click through
        if let Ok(real) = std::env::var("AIW_TEST_REAL_CC") {
            std::fs::copy(real, cc.join("settings.json")).unwrap();
        }
        std::env::set_var("CLAUDE_CONFIG_DIR", &cc);
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let mut engine = D2DEngine::new().unwrap();
        let mut surf = LayeredSurface::new(&engine).unwrap();
        let skip = |id: &str| id.starts_with("set:open_") || id == "set:github_orig" || id == "set:close" || id == "set:save" || id == "set:drag";
        for lang in ["en", "ru"] {
            for app in ["claude", "codex", "antigravity", "openchamber"] {
                // AIW_TEST_REAL_CFG: a copy of a real config.json
                let mut cfg = std::env::var("AIW_TEST_REAL_CFG")
                    .ok()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .and_then(|s| serde_json::from_str::<Config>(s.trim_start_matches('\u{feff}')).ok())
                    .unwrap_or_default();
                cfg.language = lang.into();
                let mut ui = SettingsUiState::new();
                ui.open_with(&cfg, app);
                let draw = |ui: &mut SettingsUiState, cfg: &Config, surf: &mut LayeredSurface, engine: &mut D2DEngine| -> Vec<String> {
                    match surf.begin_draw(engine, SETTINGS_DIP_W, SETTINGS_DIP_H, 1.25) {
                        Some(mut cv) => ui.draw(&mut cv, cfg, &root, None),
                        None => panic!("could not draw off-screen"),
                    }
                    surf.end_draw();
                    surf.hits.iter().map(|h| h.id.clone()).collect()
                };
                let tabs: Vec<String> = draw(&mut ui, &cfg, &mut surf, &mut engine).into_iter().filter(|h| h.starts_with("set:tab:")).collect();
                assert!(tabs.len() >= 5, "tabs: {:?}", tabs);
                for tab in &tabs {
                    for scroll in [0.0f32, 300.0, 600.0, 2000.0] {
                        ui.handle_click(tab, &mut cfg, &root);
                        ui.scroll_y = 0.0;
                        draw(&mut ui, &cfg, &mut surf, &mut engine);
                        ui.scroll(-scroll);
                        let ids = draw(&mut ui, &cfg, &mut surf, &mut engine);
                        for id in ids.iter().filter(|i| !skip(i) && !i.starts_with("set:tab:")) {
                            eprintln!("{} {} {} +{}: {}", lang, app, tab, scroll, id);
                            ui.handle_click(id, &mut cfg, &root);
                            draw(&mut ui, &cfg, &mut surf, &mut engine);
                            // Typing into a text box after clicking it
                            for ch in "#12ab\u{8}9z\r".chars() {
                                if ui.on_char(ch, &mut cfg) {
                                    draw(&mut ui, &cfg, &mut surf, &mut engine);
                                }
                            }
                            ui.handle_click(tab, &mut cfg, &root);
                            ui.scroll_y = scroll.min(ui.max_scroll);
                        }
                    }
                }
            }
        }
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        let _ = std::fs::remove_dir_all(&cc);
    }
}
