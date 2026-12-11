#![cfg_attr(not(test), windows_subsystem = "windows")]

mod advisor;
mod card_ui;
mod clawd;
mod clawd_session;
mod claude_settings;
mod config;
mod hearts;
mod history;
mod i18n;
mod jsonl;
mod log;
mod mascot;
mod online;
mod panel;
mod pill_ui;
mod providers;
mod render;
mod settings_ui;
mod skins;
mod scenes;
mod sky;
mod theme;
mod tray;
mod when;
mod win32;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect,
    IsWindowVisible, KillTimer, LoadCursorW, PostQuitMessage, SetCursor, SetTimer, SetWindowPos,
    TranslateMessage, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MSG, SWP_NOACTIVATE, SWP_NOSIZE,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER,
};

use crate::card_ui::{draw_card, measure_card, CardDrawParams, CardLayoutMetrics};
use crate::config::{resolve_widget_root, Config, ConfigStore};
use crate::history::HistoryManager;
use crate::log::{clear_stale_temp_files, init_log_path, write_widget_log};
use crate::mascot::{MascotEngine, MascotInput};
use crate::online::OnlineManager;
use crate::panel::{ClawdPanel, PANEL_DIP_H, PANEL_DIP_W};
use crate::pill_ui::PillUiState;
use crate::providers::ProvidersManager;
use crate::render::{D2DEngine, LayeredSurface};
use crate::settings_ui::{SettingsUiState, SETTINGS_DIP_H, SETTINGS_DIP_W};
use crate::skins::{active_skin, ensure_skin_dirs, skins_for_app};
use crate::sky::SkyEngine;
use crate::theme::{level_color, parse_hex_or, Color};
use crate::tray::{
    format_tray_tooltip, TrayManager, CMD_ACT_BASE, CMD_MOOD_BASE, CMD_SKIN_BASE, CMD_SKY_BASE,
    CMD_TRAY_EXIT, CMD_TRAY_OPEN_FOLDER, CMD_TRAY_RESET_POS, CMD_TRAY_SETTINGS, CMD_TRAY_TOGGLE,
    MASCOT_MENU_ACTS, MASCOT_MENU_MOODS, MASCOT_MENU_SKY, WM_TRAYICON,
};
use crate::win32::{
    compute_flyout_position, compute_taskbar_pill_target, create_layered_window,
    init_dpi_awareness, open_url_or_path, register_window_class, set_window_visible,
    window_dpi_scale, OutsideClickHook, PillDockController, SingleInstanceGuard,
};

const TIMER_ANIM_ID: usize = 1;
const TIMER_REFRESH_ID: usize = 2;
const TIMER_SMOKE_EXIT_ID: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    Pill,
    Card,
    Settings,
    Panel,
}

struct DragState {
    target: DragTarget,
    hwnd: HWND,
    start_cursor: POINT,
    start_win: (i32, i32),
    moved: bool,
}

struct AppRuntime {
    smoke: bool,
    root_dir: PathBuf,
    cfg_store: ConfigStore,
    cfg: Config,
    d2d: D2DEngine,

    pill_hwnd: HWND,
    card_hwnd: HWND,
    settings_hwnd: HWND,
    panel_hwnd: HWND,

    pill_surf: LayeredSurface,
    card_surf: LayeredSurface,
    settings_surf: LayeredSurface,
    panel_surf: LayeredSurface,
    popup_hwnd: HWND,
    popup_surf: LayeredSurface,
    popup_count: usize,
    relic_woke: bool,
    /// Smoke-test animation capture (AIW_FRAMES_DIR): frames written so far
    frames_done: u32,
    click_all: Option<ClickAll>,

    pill_ui: PillUiState,
    card_layout: CardLayoutMetrics,
    mascot: MascotEngine,
    sky: SkyEngine,
    providers: ProvidersManager,
    online: OnlineManager,
    history: HistoryManager,
    settings_ui: SettingsUiState,
    panel_ui: ClawdPanel,
    tray: TrayManager,
    pill_dock: PillDockController,
    outside_hook: OutsideClickHook,
    guard: SingleInstanceGuard,

    focused_app: String,
    pinned_idle_app: Option<String>,
    flyout_open: bool,
    last_auto_hide: Option<Instant>,

    drag: Option<DragState>,
    want_hand_cursor: bool,
    card_hover_tip: Option<(String, f32, f32)>,
    card_hist_hover_x: Option<f32>,
    card_mouse_in_mascot: Option<f32>,
    card_mouse_over: bool,
    settings_hover_tip: Option<(String, f32, f32)>,
    last_refresh: Instant,
    last_engine_poll: Instant,
}

thread_local! {
    static APP: RefCell<Option<AppRuntime>> = const { RefCell::new(None) };
}

impl AppRuntime {
    fn pill_scale(&self) -> f32 {
        window_dpi_scale(self.pill_hwnd)
    }

    fn card_scale(&self) -> f32 {
        (window_dpi_scale(self.card_hwnd) * self.cfg.window_scale as f32).clamp(0.75, 3.5)
    }

    fn dialog_scale(&self, hwnd: HWND) -> f32 {
        (window_dpi_scale(hwnd) * self.cfg.window_scale as f32).clamp(0.75, 3.5)
    }

    fn sync_dock_flags(&self) {
        let user_pinned = self.cfg.pill_left.is_some() && self.cfg.pill_top.is_some();
        self.pill_dock
            .enabled
            .store(self.cfg.show_pill && !user_pinned, Ordering::Relaxed);
        self.pill_dock.float_mode.store(
            self.cfg.pill_auto_hide.eq_ignore_ascii_case("float"),
            Ordering::Relaxed,
        );
    }

    fn refresh_telemetry(&mut self) {
        if let Some(reloaded) = self.cfg_store.reload_if_changed() {
            self.cfg = reloaded;
            self.sync_dock_flags();
        }
        let rem = self.online.remote_sessions();
        self.providers.update_all(&self.cfg, &rem);
        self.history.update_from_snapshots(&self.providers.snapshots);
        self.tray.check_limit_alerts(&self.cfg, &self.providers.snapshots);

        // Pick focused app
        let active_ids: Vec<String> = self
            .providers
            .active_snapshots()
            .iter()
            .map(|s| s.id.clone())
            .collect();
        let is_enabled = |p: &ProvidersManager, id: &str| p.get(id).is_some_and(|s| s.enabled);
        if self.pinned_idle_app.as_deref().is_some_and(|pin| !is_enabled(&self.providers, pin)) {
            self.pinned_idle_app = None;
        }
        if let Some(ref pin) = self.pinned_idle_app {
            self.focused_app = pin.clone();
        } else if !active_ids.is_empty() && !active_ids.contains(&self.focused_app) {
            self.focused_app = active_ids[0].clone();
        }
        // An app turned off in Settings is not shown: the card moves to one still on
        if !is_enabled(&self.providers, &self.focused_app) {
            if let Some(first_on) = self.providers.snapshots.iter().find(|s| s.enabled) {
                self.focused_app = first_on.id.clone();
            }
        }

        let status_page = self
            .providers
            .get(&self.focused_app)
            .map(|s| s.status_page.clone())
            .unwrap_or_default();
        self.online.poll_all(&self.cfg, &status_page);
        self.sky.maybe_poll_weather(&self.cfg, self.online.enabled);
        if self.cfg.expanded && self.focused_app == "claude" && self.cfg.show_history {
            self.history.maybe_scan_projects();
        }

        // Tasks wait while the plan's usage is high: the higher of Claude's session and week
        self.panel_ui.usage_pct = self.providers.get("claude").filter(|s| !s.is_estimate).map(|s| {
            s.pct_5h.unwrap_or(0).max(s.pct_week.unwrap_or(0)).max(0) as u32
        });
        self.panel_ui.sessions = self.providers.get("claude").map(|s| s.sessions_list.clone()).unwrap_or_default();
        let ev = self.panel_ui.poll_engine(&self.cfg, true);
        self.apply_engine_events(ev);
        let fired = self.panel_ui.tick(&self.cfg);
        // Something new to say: Clawd waves to draw attention
        if self.panel_ui.take_new_tips() > 0 && self.cfg.show_mascot {
            self.mascot.start_act("wave");
        }
        if !fired.is_empty() {
            self.mascot.start_act("jump");
            let _ = fired;
            self.render_popups();
        }

        // Widget self-update: tell once per new version, and swap in a finished download
        if let Some(rel) = self.online.widget_release() {
            if self.cfg.check_widget_updates
                && crate::online::is_newer_version(&rel.ver, crate::config::WIDGET_VERSION)
                && crate::online::mark_release_notified(&self.online.root_dir, &rel.ver)
                && !self.smoke
            {
                let lang = self.cfg.language.clone();
                self.tray.show_balloon(
                    &crate::i18n::tr_fmt(&lang, "AI Usage Widget {0} is out", &[&rel.ver]),
                    crate::i18n::tr(&lang, "Click the version line in the card's details to update."),
                    false,
                );
            }
        }
        if let Some(new_exe) = self.online.take_ready_update() {
            self.apply_widget_update(&new_exe);
            return;
        }

        self.update_tray_from_focused();
        self.last_refresh = Instant::now();
    }

    /// Chat replies and task reports: a notification and a wave while the panel is closed.
    fn apply_engine_events(&mut self, ev: crate::clawd::EngineEvents) {
        if !ev.changed {
            return;
        }
        if !self.panel_ui.open {
            for (title, body) in &ev.notify {
                if !self.smoke {
                    self.tray.show_balloon(title, body, false);
                }
            }
            if ev.wave && self.cfg.show_mascot {
                self.mascot.start_act("wave");
            }
        }
        self.panel_ui.stick_to_bottom = true;
        if self.panel_ui.open {
            self.render_panel(false);
        }
    }

    /// Put the downloaded exe in place of this one, start it and quit. The new instance
    /// waits for this one's single-instance lock (see SingleInstanceGuard::acquire).
    fn apply_widget_update(&mut self, new_exe: &std::path::Path) {
        let swapped = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|cur| crate::online::swap_in_new_exe(&cur, new_exe));
        match swapped {
            Ok(exe) => {
                crate::log::write_widget_log("update", &format!("restarting into {}", exe.display()));
                if std::process::Command::new(&exe).spawn().is_ok() {
                    self.shutdown();
                }
            }
            Err(e) => crate::log::write_widget_log("update", &format!("could not swap in the new exe: {}", e)),
        }
    }

    fn update_tray_from_focused(&mut self) {
        let active_count = self.providers.active_snapshots().len();
        let Some(cur) = self.providers.get(&self.focused_app).cloned() else {
            return;
        };
        let outer_pct = cur.pct_5h.unwrap_or(cur.pct);
        let inner_pct = cur.pct_week.unwrap_or(cur.row1_pct);
        let outer_col = level_color(outer_pct as f64)
            .unwrap_or_else(|| Color::rgb(0x34, 0xD3, 0x99));
        let inner_col = if !self.cfg.accent.trim().is_empty() {
            parse_hex_or(&self.cfg.accent, Color::rgb(0x81, 0x8C, 0xF8))
        } else {
            Color::rgb(0x81, 0x8C, 0xF8)
        };
        let tip = format_tray_tooltip(&cur, &self.cfg);
        if !self.smoke {
            self.tray.update_gauge(
                outer_pct,
                inner_pct,
                outer_col,
                inner_col,
                active_count > 0,
                &tip,
            );
        }
    }

    fn render_pill(&mut self) {
        let active_refs = self.providers.active_snapshots();
        let Some((dip_w, dip_h)) = self.pill_ui.measure(&mut self.d2d, &self.cfg, &active_refs) else {
            set_window_visible(self.pill_hwnd, false, true, true);
            return;
        };

        let scale = self.pill_scale();
        let was_visible = unsafe { IsWindowVisible(self.pill_hwnd).as_bool() };
        let focused = self.focused_app.clone();
        let flyout = self.flyout_open;
        let root_dir = self.root_dir.clone();

        if let Some(mut cv) = self.pill_surf.begin_draw(&mut self.d2d, dip_w, dip_h, scale) {
            self.pill_ui.draw(
                &mut cv,
                &self.cfg,
                &root_dir,
                &active_refs,
                &focused,
                flyout,
                None,
            );
        }

        let pos = if let (Some(lx), Some(ly)) = (self.cfg.pill_left, self.cfg.pill_top) {
            Some((lx.round() as i32, ly.round() as i32))
        } else if !was_visible {
            compute_taskbar_pill_target(
                self.pill_hwnd,
                self.cfg.pill_auto_hide.eq_ignore_ascii_case("float"),
            )
        } else {
            None
        };

        let _ = self.pill_surf.end_and_present(self.pill_hwnd, pos, 255);
        if !was_visible {
            set_window_visible(self.pill_hwnd, true, true, true);
            if pos.is_none() {
                if let Some((tx, ty)) = compute_taskbar_pill_target(
                    self.pill_hwnd,
                    self.cfg.pill_auto_hide.eq_ignore_ascii_case("float"),
                ) {
                    unsafe {
                        let _ = SetWindowPos(
                            self.pill_hwnd,
                            HWND_TOPMOST,
                            tx,
                            ty,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
    }

    fn render_card(&mut self, reposition_if_needed: bool) {
        if !self.flyout_open {
            set_window_visible(self.card_hwnd, false, self.cfg.topmost, true);
            return;
        }
        let Some(cur) = self.providers.get(&self.focused_app).cloned() else {
            return;
        };
        let active_count = self.providers.active_snapshots().len();
        let idle_count = self.providers.idle_snapshots().len();

        let layout = measure_card(
            &mut self.d2d,
            &self.cfg,
            &cur,
            active_count,
            idle_count,
            &self.history,
        );
        self.card_layout = layout;

        let mv = self.mascot.step(&MascotInput {
            app_id: &cur.id,
            pct: cur.pct as f64,
            busy: cur.busy,
            waiting: cur.waiting,
            active: cur.active,
            reset_at: cur.reset_at,
            spark_colors: &cur.spark_colors,
            crit_percent: self.cfg.crit_percent,
            mascots_rest_when_idle: self.cfg.mascots_rest_when_idle,
            area_width: layout.mascot_area.w,
            mouse_over_card: self.card_mouse_over,
            mouse_x_in_area: self.card_mouse_in_mascot,
        });

        self.sky.scene_sky_y = layout.mascot_area.y - crate::card_ui::CARD_OUTER_MARGIN;
        self.sky.scene_asleep = self.mascot.force_mood.unwrap_or(self.mascot.mood) == "sleep";
        let sky_out = self.sky.step(
            &self.cfg,
            &cur.id,
            252.0,
            48.0,
            276.0,
            layout.dip_h - 16.0,
        );
        if let Some(act) = sky_out.scene.as_ref().and_then(|s| s.mascot_act) {
            if self.cfg.show_mascot {
                self.mascot.start_act(act);
            }
        }
        let scene = sky_out.scene.clone().unwrap_or_default();
        // The Cyberpunk secret: Clawd, woken up by the noise, flickers into the Netrunner
        if scene.relic_k >= 12 {
            if !self.relic_woke && self.mascot.force_mood.is_none() && self.mascot.mood == "sleep" {
                self.mascot.force_mood = Some("idle");
                self.relic_woke = true;
            }
        } else if scene.relic_k < 0 && self.relic_woke {
            // Back to sleep, unless the mood was set by hand meanwhile
            if self.mascot.force_mood == Some("idle") {
                self.mascot.force_mood = None;
            }
            self.relic_woke = false;
        }
        let sk = if scene.jack {
            crate::skins::skins_for_app(&self.root_dir, &self.cfg, &cur.id)
                .swap_remove("netrunner")
                .unwrap_or_else(|| active_skin(&self.root_dir, &self.cfg, &cur.id))
        } else {
            active_skin(&self.root_dir, &self.cfg, &cur.id)
        };
        let badge = self.panel_ui.badge_info(&self.cfg);
        let scale = self.card_scale();

        let active_snaps: Vec<crate::providers::ProviderSnapshot> = self
            .providers
            .active_snapshots()
            .into_iter()
            .cloned()
            .collect();
        let idle_snaps: Vec<crate::providers::ProviderSnapshot> = self
            .providers
            .idle_snapshots()
            .into_iter()
            .cloned()
            .collect();
        let active_refs: Vec<&crate::providers::ProviderSnapshot> = active_snaps.iter().collect();
        let idle_refs: Vec<&crate::providers::ProviderSnapshot> = idle_snaps.iter().collect();

        let root_dir = self.root_dir.clone();
        let hist_hov = self.card_hist_hover_x;
        let tip_hov = self.card_hover_tip.clone();

        if let Some(mut cv) = self
            .card_surf
            .begin_draw(&mut self.d2d, layout.dip_w, layout.dip_h, scale)
        {
            cv.haywire = scene.haywire;
            let params = CardDrawParams {
                cfg: &self.cfg,
                root_dir: &root_dir,
                cur: &cur,
                active_list: &active_refs,
                idle_list: &idle_refs,
                mascot_vis: &mv,
                skin: &sk,
                sky_out: &sky_out,
                online: &self.online,
                history: &self.history,
                panel_badge: &badge,
                hist_hover_x: hist_hov,
                hover_tip: tip_hov,
            };
            draw_card(&mut cv, &params, &layout);
        }

        let was_visible = unsafe { IsWindowVisible(self.card_hwnd).as_bool() };
        let pos = if !was_visible || reposition_if_needed {
            let saved = match (self.cfg.flyout_left, self.cfg.flyout_top) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
            };
            Some(compute_flyout_position(
                self.pill_hwnd,
                self.card_surf.px_w,
                self.card_surf.px_h,
                saved,
            ))
        } else {
            None
        };

        let alpha = (self.cfg.opacity.clamp(0.45, 1.0) * 255.0).round() as u8;
        let _ = self.card_surf.end_and_present(self.card_hwnd, pos, alpha);
        if !was_visible {
            set_window_visible(self.card_hwnd, true, self.cfg.topmost, true);
        }
    }

    fn render_settings(&mut self, center_on_open: bool) {
        if !self.settings_ui.open {
            set_window_visible(self.settings_hwnd, false, true, false);
            return;
        }
        let scale = self.dialog_scale(self.settings_hwnd);
        let root_dir = self.root_dir.clone();
        let tip = self.settings_hover_tip.clone();

        if let Some(mut cv) =
            self.settings_surf
                .begin_draw(&mut self.d2d, SETTINGS_DIP_W, SETTINGS_DIP_H, scale)
        {
            self.settings_ui.draw(&mut cv, &self.cfg, &root_dir, tip);
        }

        let pos = if center_on_open {
            Some(compute_dialog_pos(
                self.card_hwnd,
                self.pill_hwnd,
                self.settings_surf.px_w,
                self.settings_surf.px_h,
            ))
        } else {
            None
        };
        let _ = self.settings_surf.end_and_present(self.settings_hwnd, pos, 252);
        if center_on_open {
            set_window_visible(self.settings_hwnd, true, true, false);
        }
    }

    /// The reminder pop-up: due reminders stacked in the bottom-right corner of the work area.
    fn render_popups(&mut self) {
        let h = self.panel_ui.popup_height(&mut self.d2d);
        if h <= 0.0 || !self.cfg.show_reminders {
            set_window_visible(self.popup_hwnd, false, true, true);
            self.popup_count = 0;
            return;
        }
        let scale = self.dialog_scale(self.popup_hwnd);
        if let Some(mut cv) = self.popup_surf.begin_draw(&mut self.d2d, crate::panel::POPUP_DIP_W, h, scale) {
            self.panel_ui.draw_popups(&mut cv, &self.cfg);
        }
        let mut wa = RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
                windows::Win32::UI::WindowsAndMessaging::SPI_GETWORKAREA,
                0,
                Some(&mut wa as *mut RECT as *mut std::ffi::c_void),
                Default::default(),
            );
        }
        let pos = (wa.right - self.popup_surf.px_w - 4, (wa.bottom - self.popup_surf.px_h - 4).max(wa.top));
        let _ = self.popup_surf.end_and_present(self.popup_hwnd, Some(pos), 255);
        set_window_visible(self.popup_hwnd, true, true, true);
        let n = self.panel_ui.due_reminders.len();
        if n > self.popup_count && !self.smoke {
            unsafe {
                let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK);
            }
        }
        self.popup_count = n;
    }

    fn render_panel(&mut self, position_on_open: bool) {
        if !self.panel_ui.open {
            set_window_visible(self.panel_hwnd, false, true, false);
            return;
        }
        let scale = self.dialog_scale(self.panel_hwnd);
        if let Some(mut cv) = self
            .panel_surf
            .begin_draw(&mut self.d2d, PANEL_DIP_W, PANEL_DIP_H, scale)
        {
            self.panel_ui.draw(&mut cv, &self.cfg);
        }
        let pos = if position_on_open {
            Some(compute_dialog_pos(
                self.card_hwnd,
                self.pill_hwnd,
                self.panel_surf.px_w,
                self.panel_surf.px_h,
            ))
        } else {
            None
        };
        let _ = self.panel_surf.end_and_present(self.panel_hwnd, pos, 252);
        if position_on_open {
            set_window_visible(self.panel_hwnd, true, true, false);
        }
    }

    fn toggle_flyout(&mut self) {
        if !self.flyout_open {
            if let Some(last) = self.last_auto_hide {
                if last.elapsed() < Duration::from_millis(600) {
                    return;
                }
            }
        }
        self.flyout_open = !self.flyout_open;
        if self.flyout_open {
            self.render_card(true);
        } else {
            set_window_visible(self.card_hwnd, false, self.cfg.topmost, true);
        }
        self.render_pill();
    }

    fn open_settings(&mut self) {
        let was_open = self.settings_ui.open;
        self.settings_ui.open_with(&self.cfg, &self.focused_app);
        self.render_settings(!was_open);
    }

    fn open_panel(&mut self) {
        let was_open = self.panel_ui.open;
        self.panel_ui.open = true;
        self.render_panel(!was_open);
    }

    /// Smoke-test animation capture: AIW_FRAMES_DIR gets card-NNN.bmp and pill-NNN.bmp
    /// for AIW_FRAMES_N ticks (default 40), after AIW_FRAMES_SKIP ticks.
    fn capture_frame(&mut self) {
        if !self.smoke {
            return;
        }
        let Ok(dir) = std::env::var("AIW_FRAMES_DIR") else { return };
        let n: u32 = std::env::var("AIW_FRAMES_N").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
        let skip: u32 = std::env::var("AIW_FRAMES_SKIP").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
        self.frames_done += 1;
        if self.frames_done <= skip || self.frames_done > skip + n {
            return;
        }
        let k = self.frames_done - skip;
        let d = std::path::Path::new(&dir);
        if self.flyout_open {
            let _ = self.card_surf.save_bmp(&d.join(format!("card-{:03}.bmp", k)));
        }
        let _ = self.pill_surf.save_bmp(&d.join(format!("pill-{:03}.bmp", k)));
    }

    fn click_all_step(&mut self) {
        let Some(mut ca) = self.click_all.take() else { return };
        if !self.settings_ui.open {
            self.open_settings();
            self.click_all = Some(ca);
            return;
        }
        // AIW_CLICK_ONLY=<id>: just that control (also the ones that open folders and links)
        let only = std::env::var("AIW_CLICK_ONLY").ok();
        let skip = |id: &str| match &only {
            Some(o) => id != o,
            None => id.starts_with("set:open_") || id == "set:github_orig" || id == "set:close" || id == "set:save" || id == "set:drag" || id.starts_with("set:tab:"),
        };
        let scale = self.dialog_scale(self.settings_hwnd);
        let tab = self.settings_ui.tab;
        let next = self
            .settings_surf
            .hits
            .iter()
            .find(|h| !skip(&h.id) && !ca.done.contains(&format!("{}|{}", tab, h.id)))
            .map(|h| (h.id.clone(), h.rect));
        match next {
            Some((id, r)) => {
                ca.done.insert(format!("{}|{}", tab, id));
                ca.clicks += 1;
                crate::log::write_widget_log("clickall", &format!("{} {}", tab, id));
                let (x, y) = (((r.x + r.w / 2.0) * scale) as i32, ((r.y + r.h / 2.0) * scale) as i32);
                self.on_mouse_move(self.settings_hwnd, x, y);
                self.on_mouse_up(self.settings_hwnd, x, y);
                if !self.settings_ui.open {
                    self.open_settings();
                }
                if self.settings_ui.tab != tab {
                    // A control that switched tabs: go back to the one being worked through
                    let back = format!("set:tab:{}", tab);
                    let root = self.root_dir.clone();
                    self.settings_ui.handle_click(&back, &mut self.cfg, &root);
                    self.render_settings(false);
                }
            }
            None if ca.scrolls < 8 && self.settings_ui.scroll_y < self.settings_ui.max_scroll => {
                ca.scrolls += 1;
                self.settings_ui.scroll(-260.0);
                self.render_settings(false);
            }
            None => {
                // This tab is done: the next one
                let tabs: Vec<String> = self.settings_surf.hits.iter().filter(|h| h.id.starts_with("set:tab:")).map(|h| h.id.clone()).collect();
                ca.tab_idx += 1;
                ca.scrolls = 0;
                match tabs.get(ca.tab_idx) {
                    Some(t) => {
                        let root = self.root_dir.clone();
                        self.settings_ui.handle_click(t, &mut self.cfg, &root);
                        self.settings_ui.scroll_y = 0.0;
                        self.render_settings(false);
                    }
                    None => {
                        crate::log::write_widget_log("clickall", &format!("done: {} clicks", ca.clicks));
                        self.shutdown();
                        return;
                    }
                }
            }
        }
        self.click_all = Some(ca);
    }

    fn on_anim_tick(&mut self) {
        if self.click_all.is_some() {
            self.click_all_step();
        }
        if self.guard.check_signaled() {
            self.flyout_open = true;
            self.render_card(true);
        }

        if self.flyout_open
            && self.cfg.auto_hide_flyout
            && !self.settings_ui.open
            && !self.panel_ui.open
            && self.outside_hook.poll_outside_click(std::process::id())
        {
            self.flyout_open = false;
            self.last_auto_hide = Some(Instant::now());
            set_window_visible(self.card_hwnd, false, self.cfg.topmost, true);
            self.render_pill();
        } else {
            // Drain outside click counter even when flyout isn't auto-hiding
            let _ = self.outside_hook.poll_outside_click(std::process::id());
        }

        // A chat reply or a script's end is picked up faster than the refresh
        if self.panel_ui.engine.busy() || self.panel_ui.engine.running_script() || self.panel_ui.engine.running_task().is_some() {
            if self.last_engine_poll.elapsed() >= Duration::from_millis(500) {
                self.last_engine_poll = Instant::now();
                let ev = self.panel_ui.poll_engine(&self.cfg, false);
                self.apply_engine_events(ev);
            }
        }

        // Dynamic refresh interval check if config changed refreshSeconds
        if self.last_refresh.elapsed() >= Duration::from_secs(self.cfg.refresh_seconds.max(3)) {
            self.refresh_telemetry();
        }

        let active_refs = self.providers.active_snapshots();
        self.pill_ui
            .step_walkers(&active_refs, self.cfg.mascots_rest_when_idle);
        self.render_pill();

        if self.flyout_open {
            self.render_card(false);
        }
        if self.panel_ui.open {
            self.render_panel(false);
        }
        self.capture_frame();
    }

    fn handle_tray_command(&mut self, cmd: u32) {
        match cmd {
            CMD_TRAY_TOGGLE => self.toggle_flyout(),
            CMD_TRAY_SETTINGS => self.open_settings(),
            CMD_TRAY_RESET_POS => {
                self.cfg.pill_left = None;
                self.cfg.pill_top = None;
                self.cfg.flyout_left = None;
                self.cfg.flyout_top = None;
                self.cfg_store.save(&self.cfg);
                self.sync_dock_flags();
                self.render_pill();
                if self.flyout_open {
                    self.render_card(true);
                }
            }
            CMD_TRAY_OPEN_FOLDER => open_url_or_path(&self.root_dir.to_string_lossy()),
            CMD_TRAY_EXIT => self.shutdown(),
            _ => {}
        }
    }

    fn handle_mascot_menu(&mut self) {
        let app_id = self.focused_app.clone();
        let skins = skins_for_app(&self.root_dir, &self.cfg, &app_id);
        let cur_skin = self.cfg.app(&app_id).skin.clone();
        let cmd = self.tray.show_mascot_menu(
            &self.cfg.language,
            &app_id,
            &skins,
            &cur_skin,
            self.mascot.force_mood,
        );
        if cmd == 0 {
            return;
        }
        if cmd == CMD_TRAY_SETTINGS {
            self.open_settings();
            return;
        }
        if cmd >= CMD_SKIN_BASE && cmd < CMD_ACT_BASE {
            let idx = (cmd - CMD_SKIN_BASE) as usize;
            if let Some((_, sk)) = skins.get_index(idx) {
                self.cfg.app_mut(&app_id).skin = sk.id.clone();
                self.cfg_store.save(&self.cfg);
            }
        } else if cmd >= CMD_ACT_BASE && cmd < CMD_MOOD_BASE {
            let idx = (cmd - CMD_ACT_BASE) as usize;
            if let Some(&act) = MASCOT_MENU_ACTS.get(idx) {
                self.mascot.start_act(act);
            }
        } else if cmd >= CMD_MOOD_BASE && cmd < CMD_SKY_BASE {
            let idx = (cmd - CMD_MOOD_BASE) as usize;
            if let Some(&md) = MASCOT_MENU_MOODS.get(idx) {
                self.mascot.force_mood = if md == "auto" { None } else { Some(md) };
            }
        } else if cmd >= CMD_SKY_BASE {
            let idx = (cmd - CMD_SKY_BASE) as usize;
            if let Some(&(_, tag)) = MASCOT_MENU_SKY.get(idx) {
                if tag == "live" {
                    self.sky.set_preview(None, None);
                } else if let Some(ph) = tag.strip_prefix("p:") {
                    let cur_wx = self.sky.force_wx;
                    self.sky.set_preview(Some(ph), cur_wx);
                } else if let Some(wx_s) = tag.strip_prefix("w:") {
                    if let Ok(code) = wx_s.parse::<i32>() {
                        let cur_ph = self.sky.force_phase.clone();
                        self.sky.set_preview(cur_ph.as_deref(), Some(code));
                    }
                }
            }
        }
    }

    fn on_mouse_down(&mut self, hwnd: HWND, x: i32, y: i32) {
        let target_opt = if hwnd == self.pill_hwnd {
            Some(DragTarget::Pill)
        } else if hwnd == self.card_hwnd {
            let scale = self.card_scale();
            let hit = self.card_surf.hit_test(x, y, scale).map(|h| h.id.clone());
            if matches!(hit.as_deref(), None | Some("card:drag") | Some("card:noop")) {
                Some(DragTarget::Card)
            } else {
                None
            }
        } else if hwnd == self.settings_hwnd {
            let scale = self.dialog_scale(hwnd);
            let hit = self.settings_surf.hit_test(x, y, scale).map(|h| h.id.clone());
            if hit.as_deref() == Some("set:drag") {
                Some(DragTarget::Settings)
            } else {
                None
            }
        } else if hwnd == self.panel_hwnd {
            let scale = self.dialog_scale(hwnd);
            let hit = self.panel_surf.hit_test(x, y, scale).map(|h| h.id.clone());
            if hit.as_deref() == Some("pnl:drag") {
                Some(DragTarget::Panel)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(target) = target_opt {
            unsafe {
                let mut cur = POINT::default();
                let mut wr = RECT::default();
                if GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut wr).is_ok() {
                    let _ = SetCapture(hwnd);
                    self.drag = Some(DragState {
                        target,
                        hwnd,
                        start_cursor: cur,
                        start_win: (wr.left, wr.top),
                        moved: false,
                    });
                }
            }
        }
    }

    fn on_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if let Some(ref mut d) = self.drag {
            if d.hwnd == hwnd {
                unsafe {
                    let mut cur = POINT::default();
                    if GetCursorPos(&mut cur).is_ok() {
                        let dx = cur.x - d.start_cursor.x;
                        let dy = cur.y - d.start_cursor.y;
                        if dx.abs() > 3 || dy.abs() > 3 {
                            d.moved = true;
                        }
                        if d.moved {
                            let nx = d.start_win.0 + dx;
                            let ny = d.start_win.1 + dy;
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                nx,
                                ny,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                            if d.target == DragTarget::Pill {
                                self.pill_dock.enabled.store(false, Ordering::Relaxed);
                            }
                        }
                    }
                }
                return;
            }
        }

        if hwnd == self.pill_hwnd {
            let scale = self.pill_scale();
            let hand = self
                .pill_surf
                .hit_test(x, y, scale)
                .map(|h| h.hand_cursor)
                .unwrap_or(false);
            self.want_hand_cursor = hand;
        } else if hwnd == self.card_hwnd {
            let scale = self.card_scale();
            let lx = x as f32 / scale;
            let ly = y as f32 / scale;
            self.card_mouse_over = true;
            self.mascot.idle_since = Instant::now();

            if self.card_layout.mascot_area.contains(lx, ly) {
                self.card_mouse_in_mascot = Some(lx - self.card_layout.mascot_area.x);
            } else {
                self.card_mouse_in_mascot = None;
            }

            if let Some(hc) = self.card_layout.hist_chart {
                if hc.contains(lx, ly) {
                    self.card_hist_hover_x = Some(lx - hc.x);
                } else {
                    self.card_hist_hover_x = None;
                }
            } else {
                self.card_hist_hover_x = None;
            }

            if let Some(hit) = self.card_surf.hit_test(x, y, scale) {
                self.want_hand_cursor = hit.hand_cursor;
                self.card_hover_tip = if hit.tooltip.is_empty() {
                    None
                } else {
                    Some((hit.tooltip.clone(), lx, ly))
                };
            } else {
                self.want_hand_cursor = false;
                self.card_hover_tip = None;
            }
        } else if hwnd == self.settings_hwnd {
            let scale = self.dialog_scale(hwnd);
            let lx = x as f32 / scale;
            let ly = y as f32 / scale;
            let prev_hov = self.settings_ui.hovered_id.clone();
            if let Some(hit) = self.settings_surf.hit_test(x, y, scale) {
                self.want_hand_cursor = hit.hand_cursor;
                self.settings_ui.hovered_id = hit.id.clone();
                self.settings_hover_tip = if hit.tooltip.is_empty() {
                    None
                } else {
                    Some((hit.tooltip.clone(), lx, ly))
                };
            } else {
                self.want_hand_cursor = false;
                self.settings_ui.hovered_id.clear();
                self.settings_hover_tip = None;
            }
            if self.settings_ui.hovered_id != prev_hov || self.settings_hover_tip.is_some() {
                self.render_settings(false);
            }
        } else if hwnd == self.popup_hwnd {
            let scale = self.dialog_scale(hwnd);
            self.want_hand_cursor = self.popup_surf.hit_test(x, y, scale).map(|h| h.hand_cursor).unwrap_or(false);
        } else if hwnd == self.panel_hwnd {
            let scale = self.dialog_scale(hwnd);
            self.want_hand_cursor = self
                .panel_surf
                .hit_test(x, y, scale)
                .map(|h| h.hand_cursor)
                .unwrap_or(false);
        }
    }

    fn on_mouse_up(&mut self, hwnd: HWND, x: i32, y: i32) {
        if let Some(d) = self.drag.take() {
            unsafe {
                let _ = ReleaseCapture();
            }
            if d.moved {
                unsafe {
                    let mut wr = RECT::default();
                    if GetWindowRect(d.hwnd, &mut wr).is_ok() {
                        match d.target {
                            DragTarget::Pill => {
                                self.cfg.pill_left = Some(wr.left as f64);
                                self.cfg.pill_top = Some(wr.top as f64);
                                self.cfg_store.save(&self.cfg);
                                self.sync_dock_flags();
                            }
                            DragTarget::Card => {
                                self.cfg.flyout_left = Some(wr.left as f64);
                                self.cfg.flyout_top = Some(wr.top as f64);
                                self.cfg_store.save(&self.cfg);
                            }
                            _ => {}
                        }
                    }
                }
                return;
            }
        }

        if hwnd == self.pill_hwnd {
            let scale = self.pill_scale();
            if let Some(hit_id) = self.pill_surf.hit_test(x, y, scale).map(|h| h.id.clone()) {
                if hit_id == "pill:toggle" {
                    self.toggle_flyout();
                } else if let Some(aid) = hit_id.strip_prefix("pill:app:") {
                    self.pinned_idle_app = None;
                    if self.focused_app == aid && self.flyout_open {
                        self.toggle_flyout();
                    } else {
                        self.focused_app = aid.to_string();
                        if !self.flyout_open {
                            self.flyout_open = true;
                            self.render_card(true);
                        } else {
                            self.render_card(false);
                        }
                        self.render_pill();
                    }
                }
            }
        } else if hwnd == self.card_hwnd {
            let scale = self.card_scale();
            let Some(hit_id) = self.card_surf.hit_test(x, y, scale).map(|h| h.id.clone()) else {
                return;
            };
            if hit_id == "card:exit" {
                self.shutdown();
            } else if hit_id == "card:hide" {
                self.toggle_flyout();
            } else if hit_id == "card:toggle" {
                self.cfg.expanded = !self.cfg.expanded;
                self.cfg_store.save(&self.cfg);
                if self.cfg.expanded && self.focused_app == "claude" {
                    self.history.maybe_scan_projects();
                }
                self.render_card(false);
            } else if hit_id == "card:settings" {
                self.open_settings();
            } else if hit_id == "card:panel" {
                self.open_panel();
            } else if hit_id == "card:mascot" {
                let order = self.cfg.pet_order.clone();
                self.mascot.click(&order);
                self.render_card(false);
            } else if hit_id == "card:claude_update" {
                self.online.start_claude_update();
            } else if hit_id == "card:widget_update" {
                if let Some(rel) = self.online.widget_release() {
                    if !self.smoke {
                        self.online.start_widget_update(&rel);
                    }
                }
                self.render_card(false);
            } else if let Some(aid) = hit_id.strip_prefix("card:tab:") {
                self.pinned_idle_app = None;
                self.focused_app = aid.to_string();
                self.update_tray_from_focused();
                self.render_card(false);
                self.render_pill();
            } else if let Some(aid) = hit_id.strip_prefix("card:peek:") {
                self.pinned_idle_app = Some(aid.to_string());
                self.focused_app = aid.to_string();
                self.render_card(false);
            } else if let Some(url) = hit_id.strip_prefix("card:url:") {
                open_url_or_path(url);
            }
        } else if hwnd == self.settings_hwnd {
            let scale = self.dialog_scale(hwnd);
            if let Some(hit_id) = self.settings_surf.hit_test(x, y, scale).map(|h| h.id.clone()) {
                let root = self.root_dir.clone();
                let (changed, closed, scan_pc) =
                    self.settings_ui.handle_click(&hit_id, &mut self.cfg, &root);
                if scan_pc {
                    self.panel_ui.scan_pc_now(&self.cfg);
                    self.open_panel();
                    self.panel_ui.tab = "tips";
                    self.render_panel(false);
                }
                if changed {
                    self.cfg_store.save(&self.cfg);
                    self.sync_dock_flags();
                    self.refresh_telemetry();
                    self.render_pill();
                    if self.flyout_open {
                        self.render_card(false);
                    }
                }
                if closed {
                    set_window_visible(self.settings_hwnd, false, true, false);
                } else {
                    self.render_settings(false);
                }
            }
        } else if hwnd == self.popup_hwnd {
            let scale = self.dialog_scale(hwnd);
            if let Some(hit_id) = self.popup_surf.hit_test(x, y, scale).map(|h| h.id.clone()) {
                match self.panel_ui.handle_popup_click(&hit_id, &self.cfg) {
                    crate::panel::PopupAction::OpenReminders => {
                        self.render_popups();
                        self.open_panel();
                    }
                    crate::panel::PopupAction::Redraw => {
                        self.render_popups();
                        if self.panel_ui.open {
                            self.render_panel(false);
                        }
                    }
                    crate::panel::PopupAction::None => {}
                }
            }
        } else if hwnd == self.panel_hwnd {
            let scale = self.dialog_scale(hwnd);
            if let Some(hit_id) = self.panel_surf.hit_test(x, y, scale).map(|h| h.id.clone()) {
                let closed = self.panel_ui.handle_click(&hit_id, &self.cfg);
                if closed {
                    set_window_visible(self.panel_hwnd, false, true, false);
                } else {
                    self.render_panel(false);
                }
            }
        }
    }

    fn on_right_up(&mut self, hwnd: HWND, x: i32, y: i32) {
        if hwnd == self.pill_hwnd {
            let cmd = self.tray.show_tray_menu(&self.cfg.language);
            self.handle_tray_command(cmd);
        } else if hwnd == self.card_hwnd {
            let scale = self.card_scale();
            let hit = self.card_surf.hit_test(x, y, scale).map(|h| h.id.clone());
            if hit.as_deref() == Some("card:mascot") {
                self.handle_mascot_menu();
            } else {
                let cmd = self.tray.show_tray_menu(&self.cfg.language);
                self.handle_tray_command(cmd);
            }
        }
    }

    fn shutdown(&mut self) {
        self.cfg_store.save(&self.cfg);
        unsafe {
            let _ = KillTimer(self.card_hwnd, TIMER_ANIM_ID);
            let _ = KillTimer(self.card_hwnd, TIMER_REFRESH_ID);
            let _ = DestroyWindow(self.panel_hwnd);
            let _ = DestroyWindow(self.popup_hwnd);
            let _ = DestroyWindow(self.settings_hwnd);
            let _ = DestroyWindow(self.pill_hwnd);
            let _ = DestroyWindow(self.card_hwnd);
            PostQuitMessage(0);
        }
    }
}

fn compute_dialog_pos(card_hwnd: HWND, pill_hwnd: HWND, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let mut r = RECT::default();
        if IsWindowVisible(card_hwnd).as_bool() && GetWindowRect(card_hwnd, &mut r).is_ok() {
            let x = (r.left - w - 8).max(16);
            let y = (r.bottom - h).max(16);
            return (x, y);
        }
        compute_flyout_position(pill_hwnd, w, h, None)
    }
}

fn unpack_xy(l_param: LPARAM) -> (i32, i32) {
    let x = (l_param.0 & 0xFFFF) as i16 as i32;
    let y = ((l_param.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// The window procedure. A handler that calls into Windows may get messages for our own
/// windows before it returns (ShellExecute and popup menus run a message loop of their
/// own): the app is then already borrowed, and such a message is skipped rather than
/// handled twice at once (the timers simply tick again next time).
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    match w_param.0 {
                        TIMER_ANIM_ID => app.on_anim_tick(),
                        TIMER_REFRESH_ID => {
                            app.refresh_telemetry();
                            app.render_pill();
                            if app.flyout_open {
                                app.render_card(false);
                            }
                        }
                        TIMER_SMOKE_EXIT_ID => {
                            // Test screenshot of the card, as drawn (AIW_SCREENSHOT_DIR)
                            if let Ok(dir) = std::env::var("AIW_SCREENSHOT_DIR") {
                                if app.flyout_open {
                                    let _ = app.card_surf.save_bmp(&std::path::Path::new(&dir).join("card.bmp"));
                                }
                                if app.popup_count > 0 {
                                    let _ = app.popup_surf.save_bmp(&std::path::Path::new(&dir).join("popup.bmp"));
                                }
                                let d = std::path::Path::new(&dir);
                                let _ = app.pill_surf.save_bmp(&d.join("pill.bmp"));
                                if app.settings_ui.open {
                                    let _ = app.settings_surf.save_bmp(&d.join("settings.bmp"));
                                }
                                if app.panel_ui.open {
                                    let _ = app.panel_surf.save_bmp(&d.join("panel.bmp"));
                                }
                            }
                            app.shutdown()
                        },
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAYICON => {
            let ev = (l_param.0 & 0xFFFF) as u32;
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    if ev == WM_LBUTTONUP {
                        app.toggle_flyout();
                    } else if ev == WM_RBUTTONUP {
                        let cmd = app.tray.show_tray_menu(&app.cfg.language);
                        app.handle_tray_command(cmd);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_xy(l_param);
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    app.on_mouse_down(hwnd, x, y);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = unpack_xy(l_param);
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    app.on_mouse_move(hwnd, x, y);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(l_param);
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    app.on_mouse_up(hwnd, x, y);
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(l_param);
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    app.on_right_up(hwnd, x, y);
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hand = APP.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|a| a.want_hand_cursor))
                    .unwrap_or(false)
            });
            let cur = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default();
            let _ = SetCursor(cur);
            LRESULT(1)
        }
        WM_MOUSEWHEEL => {
            let delta = ((w_param.0 >> 16) as i16) as f32 / 120.0 * 36.0;
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    if hwnd == app.settings_hwnd && app.settings_ui.open {
                        app.settings_ui.scroll(delta);
                        app.render_settings(false);
                    } else if hwnd == app.panel_hwnd && app.panel_ui.open {
                        app.panel_ui.scroll(delta);
                        app.render_panel(false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(w_param.0 as u32) {
                APP.with(|cell| {
                    if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                        if hwnd == app.settings_hwnd && app.settings_ui.open {
                            if app.settings_ui.on_char(ch, &mut app.cfg) {
                                app.cfg_store.save(&app.cfg);
                                app.render_settings(false);
                                if app.flyout_open {
                                    app.render_card(false);
                                }
                            }
                        } else if hwnd == app.panel_hwnd && app.panel_ui.open {
                            if app.panel_ui.on_char(ch, &app.cfg) {
                                app.render_panel(false);
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    app.render_pill();
                    if app.flyout_open {
                        app.render_card(false);
                    }
                    if app.settings_ui.open {
                        app.render_settings(false);
                    }
                    if app.panel_ui.open {
                        app.render_panel(false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            APP.with(|cell| {
                if let Some(app) = cell.try_borrow_mut().ok().as_mut().and_then(|g| g.as_mut()) {
                    if hwnd == app.settings_hwnd {
                        app.settings_ui.open = false;
                        set_window_visible(app.settings_hwnd, false, true, false);
                    } else if hwnd == app.panel_hwnd {
                        app.panel_ui.open = false;
                        set_window_visible(app.panel_hwnd, false, true, false);
                    } else {
                        app.shutdown();
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, w_param, l_param),
    }
}

fn run_widget() -> Result<(), String> {
    init_dpi_awareness();
    let smoke = std::env::var("AIW_SMOKE")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false);

    let root_dir = resolve_widget_root();
    init_log_path(&root_dir);
    std::panic::set_hook(Box::new(|info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".into());
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        crate::log::write_widget_log("crash", &format!("{} at {}", msg, at));
    }));
    clear_stale_temp_files();
    crate::online::remove_old_exe_after_update();

    let Some(guard) = SingleInstanceGuard::acquire(smoke) else {
        // Another instance is already running; we signaled its wake event so it reveals itself.
        return Ok(());
    };

    ensure_skin_dirs(&root_dir);
    let cfg_path = ConfigStore::resolve_path(&root_dir);
    let (mut cfg_store, cfg) = ConfigStore::load(cfg_path);

    let d2d = D2DEngine::new()?;
    let pill_surf = LayeredSurface::new(&d2d)?;
    let card_surf = LayeredSurface::new(&d2d)?;
    let settings_surf = LayeredSurface::new(&d2d)?;
    let panel_surf = LayeredSurface::new(&d2d)?;
    let popup_surf = LayeredSurface::new(&d2d)?;

    let class_name = "AIUsageWidgetRustWnd";
    register_window_class(class_name, Some(wnd_proc))?;

    let pill_hwnd = create_layered_window(class_name, "AI Usage Pill", true, true)?;
    let card_hwnd = create_layered_window(class_name, "AI Usage Widget", false, cfg.topmost)?;
    let settings_hwnd = create_layered_window(class_name, "Customize AI Usage Widget", false, true)?;
    let panel_hwnd = create_layered_window(class_name, "Clawd Panel", false, true)?;
    let popup_hwnd = create_layered_window(class_name, "Clawd Reminder", true, true)?;

    let user_pinned = cfg.pill_left.is_some() && cfg.pill_top.is_some();
    let pill_dock = PillDockController::start(
        pill_hwnd,
        cfg.show_pill && !user_pinned,
        cfg.pill_auto_hide.eq_ignore_ascii_case("float"),
    );
    let outside_hook = OutsideClickHook::start();
    let tray = TrayManager::new(card_hwnd, smoke);

    let flyout_open = cfg.show_flyout_on_start;
    let online = OnlineManager::new(!smoke, root_dir.clone());
    let history = HistoryManager::new(&root_dir, smoke);
    let providers = ProvidersManager::new(smoke);

    // Ensure config_store knows current mtime
    let _ = &mut cfg_store;

    let mut runtime = AppRuntime {
        smoke,
        root_dir,
        cfg_store,
        cfg,
        d2d,
        pill_hwnd,
        card_hwnd,
        settings_hwnd,
        panel_hwnd,
        pill_surf,
        card_surf,
        settings_surf,
        panel_surf,
        popup_hwnd,
        popup_surf,
        popup_count: 0,
        relic_woke: false,
        frames_done: 0,
        click_all: None,
        pill_ui: PillUiState::new(),
        card_layout: CardLayoutMetrics::default(),
        mascot: MascotEngine::new(),
        sky: SkyEngine::new(),
        providers,
        online,
        history,
        settings_ui: SettingsUiState::new(),
        panel_ui: ClawdPanel::new(smoke),
        tray,
        pill_dock,
        outside_hook,
        guard,
        focused_app: "claude".to_string(),
        pinned_idle_app: None,
        flyout_open,
        last_auto_hide: None,
        drag: None,
        want_hand_cursor: false,
        card_hover_tip: None,
        card_hist_hover_x: None,
        card_mouse_in_mascot: None,
        card_mouse_over: false,
        settings_hover_tip: None,
        last_refresh: Instant::now(),
        last_engine_poll: Instant::now(),
    };

    runtime.mascot.start_act("jump");
    if smoke {
        // Test switches: open the card at once, start a theme's secret now
        if std::env::var("AIW_OPEN_CARD").map(|v| v == "1").unwrap_or(false) {
            runtime.flyout_open = true;
        }
        if std::env::var("AIW_CLICK_ALL").map(|v| v == "settings").unwrap_or(false) {
            runtime.click_all = Some(ClickAll::default());
        }
        if let Ok(id) = std::env::var("AIW_SCENE_SECRET") {
            runtime.sky.force_secret(&id);
        }
        // A reminder already due, so the pop-up shows (its text from AIW_TEST_REMINDER)
        if let Ok(text) = std::env::var("AIW_TEST_REMINDER") {
            let home = runtime.panel_ui.clawd_home(&runtime.cfg);
            for (i, t) in text.split('|').enumerate() {
                let _ = crate::panel::create_reminder_file(&home, chrono::Local::now() - chrono::Duration::minutes(5 - i as i64), t.trim(), "");
            }
        }
    }
    runtime.refresh_telemetry();
    runtime.render_pill();
    if smoke {
        if std::env::var("AIW_OPEN_SETTINGS").map(|v| v == "1").unwrap_or(false) {
            runtime.open_settings();
        }
        if let Ok(tab) = std::env::var("AIW_OPEN_PANEL") {
            runtime.panel_ui.tab = match tab.as_str() {
                "reminders" => "reminders",
                "lists" => "lists",
                "tasks" => "tasks",
                "actions" => "actions",
                "tips" => "tips",
                _ => "chat",
            };
            runtime.open_panel();
        }
    }
    if runtime.flyout_open {
        runtime.render_card(true);
    }

    unsafe {
        let _ = SetTimer(card_hwnd, TIMER_ANIM_ID, 65, None);
        let refresh_ms = (runtime.cfg.refresh_seconds.max(3) * 1000) as u32;
        let _ = SetTimer(card_hwnd, TIMER_REFRESH_ID, refresh_ms, None);
        if smoke {
            let smoke_ms = std::env::var("AIW_SMOKE_MS")
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1200);
            let _ = SetTimer(card_hwnd, TIMER_SMOKE_EXIT_ID, smoke_ms, None);
        }
    }

    APP.with(|cell| {
        *cell.borrow_mut() = Some(runtime);
    });

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| {
        *cell.borrow_mut() = None;
    });

    Ok(())
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let Err(e) = run_widget() {
        write_widget_log("startup", &e);
        std::process::exit(1);
    }
    unsafe {
        CoUninitialize();
    }
}

/// Smoke-test driver state for AIW_CLICK_ALL (see AppRuntime::click_all_step).
#[derive(Default)]
struct ClickAll {
    done: std::collections::HashSet<String>,
    tab_idx: usize,
    scrolls: u32,
    clicks: u32,
}
