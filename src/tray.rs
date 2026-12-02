// System Tray Icon (`Shell_NotifyIconW`), Dynamic #2 Concentric Orbital Gauge ARGB Icon,
// Balloon Notifications, and Win32 Popup Menus (Tray + Mascot Right-Click).

use std::collections::HashMap;
use std::ffi::c_void;

use chrono::Local;
use indexmap::IndexMap;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, HMENU, ICONINFO, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, WM_APP,
};

use crate::config::{format_reset_span, Config};
use crate::i18n::{tr, tr_fmt, weekday_short};
use crate::providers::ProviderSnapshot;
use crate::skins::Skin;
use crate::theme::Color;
use crate::win32::wide_null;

pub const WM_TRAYICON: u32 = WM_APP + 42;

// Menu command IDs
pub const CMD_TRAY_TOGGLE: u32 = 1001;
pub const CMD_TRAY_SETTINGS: u32 = 1002;
pub const CMD_TRAY_RESET_POS: u32 = 1003;
pub const CMD_TRAY_OPEN_FOLDER: u32 = 1004;
pub const CMD_TRAY_EXIT: u32 = 1005;

pub const CMD_SKIN_BASE: u32 = 2000;
pub const CMD_ACT_BASE: u32 = 3000;
pub const CMD_MOOD_BASE: u32 = 4000;
pub const CMD_SKY_BASE: u32 = 5000;

pub const MASCOT_MENU_ACTS: &[&str] = &[
    "jump",
    "turn",
    "coin-hop",
    "peekaboo",
    "waddle",
    "celebrate",
    "sneeze",
    "wink",
    "boop",
    "soul",
];

pub const MASCOT_MENU_MOODS: &[&str] = &["auto", "work", "idle", "wait", "sleep", "dead"];

pub const MASCOT_MENU_SKY: &[(&str, &str)] = &[
    ("Live", "live"),
    ("Dawn", "p:dawn"),
    ("Day", "p:day"),
    ("Dusk", "p:dusk"),
    ("Night", "p:night"),
    ("Clear", "w:0"),
    ("Cloudy", "w:3"),
    ("Fog", "w:45"),
    ("Rain", "w:63"),
    ("Snow", "w:73"),
    ("Thunderstorm", "w:95"),
];

/// Renders Concept #2: Windows 11 Fluent dark-glass squircle with glowing concentric dual
/// progress arcs (outer = 5h/primary usage, inner = weekly/secondary usage) + luminous core dot.
fn create_orbital_gauge_hicon(
    outer_pct: i32,
    inner_pct: i32,
    outer_col: Color,
    inner_col: Color,
    active: bool,
) -> Option<HICON> {
    const SZ: usize = 32;
    let mut pixels = [0u32; SZ * SZ];
    let inv = 1.0 / SZ as f32;
    let fsz = SZ as f32;

    let sweep1 = if active {
        (outer_pct.clamp(4, 100) as f32 / 100.0).min(0.995) * std::f32::consts::TAU
    } else {
        0.35 * std::f32::consts::TAU
    };
    let sweep2 = if active {
        (inner_pct.clamp(6, 100) as f32 / 100.0).min(0.995) * std::f32::consts::TAU
    } else {
        0.22 * std::f32::consts::TAU
    };

    let r1 = 0.328f32;
    let th1 = 0.046f32;
    let r2 = 0.196f32;
    let th2 = 0.039f32;
    let r_core = 0.060f32;

    let c1 = if active {
        outer_col
    } else {
        Color::rgb(0x52, 0x52, 0x5B)
    };
    let c2 = if active {
        inner_col
    } else {
        Color::rgb(0x3F, 0x3F, 0x46)
    };

    let arc_dist = |dx: f32, dy: f32, radius: f32, sweep: f32| -> f32 {
        let ang = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
        if ang <= sweep {
            (dx.hypot(dy) - radius).abs()
        } else {
            let d0 = dx.hypot(dy + radius);
            let ex = radius * sweep.sin();
            let ey = -radius * sweep.cos();
            let d1 = (dx - ex).hypot(dy - ey);
            d0.min(d1)
        }
    };

    // 2x2 supersampled SDF rasterizer -> ultra-crisp at 100%-225% Windows 11 taskbar DPI
    for y in 0..SZ {
        for x in 0..SZ {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..2 {
                for sx in 0..2 {
                    let u = (x as f32 + (sx as f32 + 0.5) * 0.5) * inv;
                    let v = (y as f32 + (sy as f32 + 0.5) * 0.5) * inv;
                    let dx = u - 0.5;
                    let dy = v - 0.5;

                    let b = 0.465f32;
                    let rc = 0.215f32;
                    let qx = dx.abs() - (b - rc);
                    let qy = dy.abs() - (b - rc);
                    let d_box = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rc;

                    let box_cov = (0.5 - d_box * fsz).clamp(0.0, 1.0);
                    if box_cov <= 0.0 {
                        continue;
                    }

                    // Dark glass squircle gradient (#252530 -> #111117)
                    let t_grad = ((v - 0.04) / 0.92).clamp(0.0, 1.0);
                    let mut r = 37.0 + (17.0 - 37.0) * t_grad;
                    let mut g = 37.0 + (17.0 - 37.0) * t_grad;
                    let mut bl = 48.0 + (23.0 - 48.0) * t_grad;

                    // Subtle ring tracks
                    let rad = dx.hypot(dy);
                    let tr1_cov = (0.5 - ((rad - r1).abs() - th1) * fsz).clamp(0.0, 1.0) * 0.12;
                    let tr2_cov = (0.5 - ((rad - r2).abs() - th2) * fsz).clamp(0.0, 1.0) * 0.10;
                    let tr_cov = tr1_cov.max(tr2_cov);
                    r += (255.0 - r) * tr_cov;
                    g += (255.0 - g) * tr_cov;
                    bl += (255.0 - bl) * tr_cov;

                    // Outer arc + neon glow
                    let d1 = arc_dist(dx, dy, r1, sweep1);
                    let glow1 = if active {
                        (-(d1 - th1).max(0.0) * 18.0).exp() * 0.34
                    } else {
                        0.0
                    };
                    let cov1 = (0.5 - (d1 - th1) * fsz).clamp(0.0, 1.0);
                    let w1 = (cov1 + glow1 * (1.0 - cov1)).clamp(0.0, 1.0);
                    r += (c1.r as f32 - r) * w1;
                    g += (c1.g as f32 - g) * w1;
                    bl += (c1.b as f32 - bl) * w1;

                    // Inner arc + neon glow
                    let d2 = arc_dist(dx, dy, r2, sweep2);
                    let glow2 = if active {
                        (-(d2 - th2).max(0.0) * 19.0).exp() * 0.30
                    } else {
                        0.0
                    };
                    let cov2 = (0.5 - (d2 - th2) * fsz).clamp(0.0, 1.0);
                    let w2 = (cov2 + glow2 * (1.0 - cov2)).clamp(0.0, 1.0);
                    r += (c2.r as f32 - r) * w2;
                    g += (c2.g as f32 - g) * w2;
                    bl += (c2.b as f32 - bl) * w2;

                    // Center core dot
                    if active {
                        let glow_c = (-(rad - r_core).max(0.0) * 22.0).exp() * 0.38;
                        r += (0xFD as f32 - r) * glow_c;
                        g += (0xE6 as f32 - g) * glow_c;
                        bl += (0x8A as f32 - bl) * glow_c;
                    }
                    let cov_c = (0.5 - (rad - r_core) * fsz).clamp(0.0, 1.0);
                    let (cr, cg, cb) = if active {
                        (255.0, 250.0, 235.0)
                    } else {
                        (113.0, 113.0, 122.0)
                    };
                    r += (cr - r) * cov_c;
                    g += (cg - g) * cov_c;
                    bl += (cb - bl) * cov_c;

                    // Specular squircle rim highlight
                    let bw = 1.0 / fsz;
                    let rim = (0.5 - ((d_box + bw * 0.5).abs() - bw * 0.5) * fsz).clamp(0.0, 1.0);
                    let rim_alpha = rim * (0.30 - 0.14 * t_grad);
                    r += (255.0 - r) * rim_alpha;
                    g += (255.0 - g) * rim_alpha;
                    bl += (255.0 - bl) * rim_alpha;

                    acc_r += r * box_cov;
                    acc_g += g * box_cov;
                    acc_b += bl * box_cov;
                    acc_a += box_cov;
                }
            }

            let a_f = (acc_a * 0.25).clamp(0.0, 1.0);
            if a_f > 0.002 {
                let a = (a_f * 255.0).round() as u32;
                let inv_a = 1.0 / acc_a.max(1e-5);
                let nr = (acc_r * inv_a).round().clamp(0.0, 255.0) as u32;
                let ng = (acc_g * inv_a).round().clamp(0.0, 255.0) as u32;
                let nb = (acc_b * inv_a).round().clamp(0.0, 255.0) as u32;
                pixels[y * SZ + x] = (a << 24) | (nr << 16) | (ng << 8) | nb;
            }
        }
    }

    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SZ as i32,
                biHeight: -(SZ as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(hbmp_color): Result<HBITMAP, _> =
            CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, SZ * SZ);
        }
        let hbmp_mask = CreateBitmap(SZ as i32, SZ as i32, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbmp_mask,
            hbmColor: hbmp_color,
        };
        let hicon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(hbmp_color);
        let _ = DeleteObject(hbmp_mask);
        let _ = DeleteDC(dc);
        hicon
    }
}

pub fn format_tray_tooltip(snap: &ProviderSnapshot, cfg: &Config) -> String {
    let lang = &cfg.language;
    let raw_title = snap.title.trim_end_matches(" USAGE").trim();
    let mut chars = raw_title.chars();
    let title_case = match chars.next() {
        Some(f) => format!("{}{}", f.to_uppercase(), chars.as_str().to_lowercase()),
        None => snap.id.clone(),
    };
    let mut tip = format!(
        "{}: {}{} ({})",
        title_case, snap.display_num, snap.display_unit, snap.model_badge
    );
    let now = Local::now();
    if let Some(r) = snap.reset_at.filter(|&dt| dt > now) {
        if cfg.tray_reset_clock {
            let day_prefix = if r.date_naive() == now.date_naive() {
                String::new()
            } else if r.date_naive() == (now + chrono::Duration::days(1)).date_naive() {
                format!("{} ", tr(lang, "tmrw"))
            } else {
                use chrono::Datelike;
                format!("{} ", weekday_short(lang, r.weekday().num_days_from_monday()))
            };
            let clock = format!("{}{}", day_prefix, r.format("%H:%M"));
            tip.push_str(&format!(" · {}", tr_fmt(lang, "resets {0}", &[&clock])));
        } else {
            tip.push_str(&format!(
                " · {}",
                tr_fmt(lang, "resets in {0}", &[&format_reset_span(r, lang)])
            ));
        }
    }
    tip
}

pub struct TrayManager {
    hwnd: HWND,
    added: bool,
    last_icon: Option<HICON>,
    last_badge_key: String,
    alert_levels: HashMap<String, u8>,
}

impl TrayManager {
    pub fn new(hwnd: HWND, smoke: bool) -> Self {
        let mut t = Self {
            hwnd,
            added: false,
            last_icon: None,
            last_badge_key: String::new(),
            alert_levels: HashMap::new(),
        };
        if !smoke {
            t.update_gauge(
                0,
                0,
                Color::rgb(0x34, 0xD3, 0x99),
                Color::rgb(0x81, 0x8C, 0xF8),
                false,
                "AI Usage Taskbar Widget",
            );
        }
        t
    }

    pub fn update_gauge(
        &mut self,
        outer_pct: i32,
        inner_pct: i32,
        outer_col: Color,
        inner_col: Color,
        active: bool,
        tooltip: &str,
    ) {
        let key = format!(
            "{}|{}|{:08X}|{:08X}|{}|{}",
            outer_pct,
            inner_pct,
            outer_col.to_argb_u32(),
            inner_col.to_argb_u32(),
            active,
            tooltip
        );
        if key == self.last_badge_key && self.added {
            return;
        }
        self.last_badge_key = key;

        let new_icon = create_orbital_gauge_hicon(outer_pct, inner_pct, outer_col, inner_col, active);
        unsafe {
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_TIP | if new_icon.is_some() { NIF_ICON } else { Default::default() },
                uCallbackMessage: WM_TRAYICON,
                hIcon: new_icon.unwrap_or_default(),
                ..Default::default()
            };
            let tip_utf16: Vec<u16> = tooltip.encode_utf16().take(127).collect();
            nid.szTip[..tip_utf16.len()].copy_from_slice(&tip_utf16);

            let action = if self.added { NIM_MODIFY } else { NIM_ADD };
            if Shell_NotifyIconW(action, &nid).as_bool() {
                self.added = true;
            }
            if let Some(old) = self.last_icon.replace(new_icon.unwrap_or_default()) {
                if !old.is_invalid() {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    pub fn show_balloon(&self, title: &str, body: &str, warning: bool) {
        if !self.added {
            return;
        }
        unsafe {
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                uFlags: NIF_INFO,
                dwInfoFlags: if warning { NIIF_WARNING } else { NIIF_INFO },
                ..Default::default()
            };
            let t_u16: Vec<u16> = title.encode_utf16().take(63).collect();
            let b_u16: Vec<u16> = body.encode_utf16().take(255).collect();
            nid.szInfoTitle[..t_u16.len()].copy_from_slice(&t_u16);
            nid.szInfo[..b_u16.len()].copy_from_slice(&b_u16);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn check_limit_alerts(&mut self, cfg: &Config, snapshots: &[ProviderSnapshot]) {
        let warn = cfg.warn_percent;
        let crit = cfg.crit_percent;
        let lang = &cfg.language;

        for s in snapshots {
            if !s.enabled || s.is_estimate {
                continue;
            }
            let pct = s.pct as f64;
            let level = if pct >= crit {
                2
            } else if pct >= warn {
                1
            } else {
                0
            };
            let Some(&prev) = self.alert_levels.get(&s.id) else {
                self.alert_levels.insert(s.id.clone(), level);
                continue;
            };
            self.alert_levels.insert(s.id.clone(), level);
            if level <= prev || !cfg.notify_on_limits {
                continue;
            }

            let raw_title = s.title.trim_end_matches(" USAGE").trim();
            let mut chars = raw_title.chars();
            let name = match chars.next() {
                Some(f) => format!("{}{}", f.to_uppercase(), chars.as_str().to_lowercase()),
                None => s.id.clone(),
            };
            let val = format!("{}{}", s.display_num, s.display_unit);
            let mut title = tr_fmt(lang, "{0} at {1}", &[&name, &val]);
            if level == 2 {
                title.push_str(tr(lang, " - nearly at the limit"));
            }
            let body = if s.reset_line.is_empty() {
                tr(lang, "Usage limit warning").to_string()
            } else {
                s.reset_line.clone()
            };
            self.show_balloon(&title, &body, level == 2);
        }
    }

    pub fn show_tray_menu(&self, lang: &str) -> u32 {
        unsafe {
            let Ok(menu): Result<HMENU, _> = CreatePopupMenu() else {
                return 0;
            };
            let append = |id: u32, en: &str| {
                let w = wide_null(tr(lang, en));
                let _ = AppendMenuW(menu, MF_STRING, id as usize, windows::core::PCWSTR(w.as_ptr()));
            };
            append(CMD_TRAY_TOGGLE, "Show / Hide Floating Card");
            append(CMD_TRAY_SETTINGS, "Customize Skins & Themes...");
            append(CMD_TRAY_RESET_POS, "Reset Dock Positions");
            append(CMD_TRAY_OPEN_FOLDER, "Open Widget Folder");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            append(CMD_TRAY_EXIT, "Exit");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            )
            .0 as u32;
            let _ = DestroyMenu(menu);
            cmd
        }
    }

    pub fn show_mascot_menu(
        &self,
        lang: &str,
        app_id: &str,
        skins: &IndexMap<String, Skin>,
        cur_skin: &str,
        force_mood: Option<&str>,
    ) -> u32 {
        unsafe {
            let Ok(root): Result<HMENU, _> = CreatePopupMenu() else {
                return 0;
            };

            // 1. Skins submenu
            if let Ok(m_skins) = CreatePopupMenu() {
                for (idx, (_, sk)) in skins.iter().enumerate() {
                    let flags = MF_STRING | if sk.id == cur_skin { MF_CHECKED } else { MF_UNCHECKED };
                    let w = wide_null(&sk.name);
                    let _ = AppendMenuW(
                        m_skins,
                        flags,
                        (CMD_SKIN_BASE as usize) + idx,
                        windows::core::PCWSTR(w.as_ptr()),
                    );
                }
                let hdr = wide_null(&tr_fmt(lang, "Skin ({0})", &[app_id]));
                let _ = AppendMenuW(root, MF_POPUP, m_skins.0 as usize, windows::core::PCWSTR(hdr.as_ptr()));
            }

            // 2. Play Animation submenu
            if let Ok(m_acts) = CreatePopupMenu() {
                for (idx, act) in MASCOT_MENU_ACTS.iter().enumerate() {
                    let w = wide_null(act);
                    let _ = AppendMenuW(
                        m_acts,
                        MF_STRING,
                        (CMD_ACT_BASE as usize) + idx,
                        windows::core::PCWSTR(w.as_ptr()),
                    );
                }
                let hdr = wide_null(tr(lang, "Play Animation"));
                let _ = AppendMenuW(root, MF_POPUP, m_acts.0 as usize, windows::core::PCWSTR(hdr.as_ptr()));
            }

            // 3. Mascot Mood submenu
            if let Ok(m_mood) = CreatePopupMenu() {
                for (idx, md) in MASCOT_MENU_MOODS.iter().enumerate() {
                    let checked = if *md == "auto" {
                        force_mood.is_none()
                    } else {
                        force_mood == Some(*md)
                    };
                    let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
                    let w = wide_null(md);
                    let _ = AppendMenuW(
                        m_mood,
                        flags,
                        (CMD_MOOD_BASE as usize) + idx,
                        windows::core::PCWSTR(w.as_ptr()),
                    );
                }
                let hdr = wide_null(tr(lang, "Mascot Mood"));
                let _ = AppendMenuW(root, MF_POPUP, m_mood.0 as usize, windows::core::PCWSTR(hdr.as_ptr()));
            }

            // 4. Sky preview submenu
            if let Ok(m_sky) = CreatePopupMenu() {
                for (idx, (lbl, tag)) in MASCOT_MENU_SKY.iter().enumerate() {
                    let w = wide_null(tr(lang, lbl));
                    let _ = AppendMenuW(
                        m_sky,
                        MF_STRING,
                        (CMD_SKY_BASE as usize) + idx,
                        windows::core::PCWSTR(w.as_ptr()),
                    );
                    if *tag == "p:night" {
                        let _ = AppendMenuW(m_sky, MF_SEPARATOR, 0, None);
                    }
                }
                let hdr = wide_null(tr(lang, "Sky (preview)"));
                let _ = AppendMenuW(root, MF_POPUP, m_sky.0 as usize, windows::core::PCWSTR(hdr.as_ptr()));
            }

            let _ = AppendMenuW(root, MF_SEPARATOR, 0, None);
            let edit_lbl = wide_null(tr(lang, "Customize Widget..."));
            let _ = AppendMenuW(
                root,
                MF_STRING,
                CMD_TRAY_SETTINGS as usize,
                windows::core::PCWSTR(edit_lbl.as_ptr()),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                root,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            )
            .0 as u32;
            let _ = DestroyMenu(root);
            cmd
        }
    }
}

impl Drop for TrayManager {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if let Some(ic) = self.last_icon.take() {
                if !ic.is_invalid() {
                    let _ = DestroyIcon(ic);
                }
            }
        }
    }
}
