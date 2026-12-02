// Unified 18x12 pixel mascot engine:
//   - Claude:      1:1 port of Clawd from Enhed/clawd-usage-winwidget (glyphs, 3D turns, burrow, soul, click acts)
//   - Codex:       Dex-CRT (retro phosphor CRT terminal bot with blinking antenna)
//   - Antigravity: Astro (zero-G space explorer with cosmic visor & pulsing thruster ring)
//   - OpenChamber: Forge (brass reactor containment golem with orbiting multi-model sparks)

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};

use crate::hearts::{health_tier, heart_halves, PixelRect};
use crate::skins::Skin;
use crate::theme::{parse_hex_or, Color};

pub const MASCOT_PX: f32 = 2.0;
pub const MASCOT_PY: f32 = 2.2;
pub const MASCOT_W: f32 = 18.0 * MASCOT_PX;
pub const MASCOT_SINK: f32 = 2.0 * MASCOT_PY;
pub const BURROW_DIG: i32 = 4;

pub const MINI_PX: f32 = 1.05;
pub const MINI_PY: f32 = 1.15;

#[derive(Clone, Copy, Debug)]
pub struct MascotPalette {
    pub body: Color,
    pub visor: Color,
    pub eyes: Color,
    pub accent: Color,
}

pub fn default_palette(app_id: &str) -> MascotPalette {
    match app_id {
        "codex" => MascotPalette {
            body: Color::rgb(0x34, 0xD3, 0x99),
            visor: Color::rgb(0x06, 0x2E, 0x22),
            eyes: Color::rgb(0xD1, 0xFA, 0xE5),
            accent: Color::rgb(0x05, 0x96, 0x69),
        },
        "antigravity" => MascotPalette {
            body: Color::rgb(0xE0, 0xE7, 0xFF),
            visor: Color::rgb(0x1E, 0x1B, 0x4B),
            eyes: Color::rgb(0xC0, 0x84, 0xFC),
            accent: Color::rgb(0x81, 0x8C, 0xF8),
        },
        "openchamber" => MascotPalette {
            body: Color::rgb(0xF5, 0x9E, 0x0B),
            visor: Color::rgb(0x1C, 0x19, 0x17),
            eyes: Color::rgb(0x22, 0xD3, 0xEE),
            accent: Color::rgb(0xD9, 0x77, 0x06),
        },
        _ => MascotPalette {
            body: Color::rgb(0xD7, 0x77, 0x57),
            visor: Color::rgb(0x14, 0x14, 0x16),
            eyes: Color::rgb(0x14, 0x14, 0x16),
            accent: Color::rgb(0xFB, 0xBF, 0x24),
        },
    }
}

fn quad_bits(ch: char) -> u8 {
    match ch {
        ' ' => 0,
        '█' => 15,
        '▀' => 3,
        '▄' => 12,
        '▌' => 5,
        '▐' => 10,
        '▘' => 1,
        '▝' => 2,
        '▖' => 4,
        '▗' => 8,
        '▛' => 7,
        '▜' => 11,
        '▙' => 13,
        '▟' => 14,
        _ => 0,
    }
}

fn clawd_arms(arms: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match arms {
        "up" => ("▗▟", "▄", " ▜", "█▘"),
        "right" => (" ▐", "▄", "▝▜", "█▘"),
        "left" => ("▗▟", "", " ▜", "█▀"),
        _ => (" ▐", "", "▝▜", "█▀"),
    }
}

fn clawd_feet(feet: &str) -> &'static str {
    match feet {
        "left" => " ▝▝      ",
        "right" => "      ▝▝ ",
        _ => " ▝▝   ▝▝ ",
    }
}

fn clawd_facing(name: &str) -> Option<[(&'static str, usize, usize); 3]> {
    Some(match name {
        "right-12" => [(" ▐█▜██▛█ ", 2, 8), ("▝▜██████▀", 2, 7), (" ▝▝   ▝▝ ", 0, 0)],
        "right-30" => [("  █▛██▛▌ ", 2, 7), (" ▝█████▛ ", 2, 7), ("  ▘▘  ▘▘ ", 0, 0)],
        "right-55" => [("  ▐█▛█▜  ", 3, 7), ("  ▐████  ", 3, 7), ("  ▝▝ ▝▝  ", 0, 0)],
        "right-75" => [("   ██▛▌  ", 3, 6), ("   ███▌  ", 3, 6), ("   ▘  ▘  ", 0, 0)],
        "edge" => [("   ▐██   ", 4, 6), ("   ▐██   ", 4, 6), ("   ▝ ▝   ", 0, 0)],
        "back-105" => [("   ███▌  ", 3, 6), ("   ███▌  ", 3, 6), ("   ▘  ▘  ", 0, 0)],
        "back-125" => [("  ▐████  ", 3, 7), ("  ▐████  ", 3, 7), ("  ▝▝ ▝▝  ", 0, 0)],
        "back-150" => [("  █████▌ ", 2, 7), (" ▝█████▛ ", 2, 7), ("  ▘▘  ▘▘ ", 0, 0)],
        "back" => [(" ▐██████ ", 2, 8), ("▝▜██████▀", 2, 7), (" ▝▝   ▝▝ ", 0, 0)],
        "left-75" => [("   ▛██▌  ", 3, 6), ("   ███▌  ", 3, 6), ("   ▘  ▘  ", 0, 0)],
        "left-55" => [("  ▐▜▛██  ", 3, 7), ("  ▐████  ", 3, 7), ("  ▝▝ ▝▝  ", 0, 0)],
        "left-30" => [("  ▛██▛█▌ ", 2, 7), (" ▝█████▛ ", 2, 7), ("  ▘  ▘  ", 0, 0)],
        "left-12" => [(" ▐▛███▜█ ", 2, 8), ("▝▜██████▀", 2, 7), (" ▝▝   ▝▝ ", 0, 0)],
        _ => return None,
    })
}

fn eye_shapes(shape: &str) -> &'static str {
    match shape {
        "left" => "0,0 0,1",
        "right" => "2,0 2,1",
        "closed" | "blink" | "yawn" => "0,3 1,3",
        "wink" => "1,2 1,3;0,3 1,3",
        "happy" => "0,3 1,2 2,3",
        "focus" => "1,3",
        "wide" => "0,1 1,1 0,2 1,2 0,3 1,3",
        "x" | "gasp" => "0,1 2,1 1,2 0,3 2,3",
        _ => "1,2 1,3",
    }
}

#[derive(Clone, Debug)]
pub struct MascotFrame {
    pub feet: &'static str,
    pub look: i32,
    pub eyes: &'static str,
    pub arms: &'static str,
    pub flip: bool,
    pub lift: f32,
    pub off: i32,
    pub x: i32,
    pub facing: &'static str,
    pub poof: &'static str,
    pub shadow: &'static str,
    pub soul: f32,
    pub soul_t: i32,
    pub dig: i32,
    pub spray: i32,
}

impl Default for MascotFrame {
    fn default() -> Self {
        Self {
            feet: "both",
            look: 0,
            eyes: "open",
            arms: "down",
            flip: false,
            lift: 0.0,
            off: 0,
            x: 0,
            facing: "",
            poof: "",
            shadow: "",
            soul: 0.0,
            soul_t: 0,
            dig: 0,
            spray: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SeqStep {
    eyes: &'static str,
    arms: &'static str,
    feet: &'static str,
    off: i32,
    x: i32,
    facing: &'static str,
    poof: &'static str,
    shadow: &'static str,
}

fn mk_frames(
    pose: &'static str,
    n: usize,
    off: i32,
    x: i32,
    poof: &'static str,
    shadow: &'static str,
) -> Vec<SeqStep> {
    let step = if let Some(face) = pose.strip_prefix("face:") {
        SeqStep {
            eyes: "open",
            arms: "down",
            feet: "both",
            off,
            x,
            facing: face,
            poof,
            shadow,
        }
    } else {
        let expanded = match pose {
            "default" => "open/down/both",
            "arms-up" => "open/up/both",
            "look-left" => "left/down/both",
            "look-right" => "right/down/both",
            other => other,
        };
        let mut parts = expanded.split('/');
        let eyes = parts.next().unwrap_or("open");
        let arms = parts.next().unwrap_or("down");
        let feet = parts.next().unwrap_or("both");
        SeqStep {
            eyes,
            arms,
            feet,
            off,
            x,
            facing: "",
            poof,
            shadow,
        }
    };
    vec![step; n]
}

fn clawd_turn(faces: &[&'static str], shadow: &'static str) -> Vec<SeqStep> {
    let mut out = Vec::new();
    for &f in faces {
        out.push(SeqStep {
            eyes: "open",
            arms: "down",
            feet: "both",
            off: 0,
            x: 0,
            facing: f,
            poof: "",
            shadow,
        });
    }
    out
}

fn clawd_seqs() -> &'static Vec<(&'static str, Vec<SeqStep>)> {
    static SEQS: OnceLock<Vec<(&'static str, Vec<SeqStep>)>> = OnceLock::new();
    SEQS.get_or_init(|| {
        let mut cr = mk_frames("default", 1, 1, 0, "dot", "");
        cr.extend(mk_frames("default", 1, 1, 0, "wave", ""));
        let bo = mk_frames("default", 1, 0, 0, "", "");
        let mut ts = mk_frames("closed/down/both", 1, 0, 0, "", "");
        ts.extend(bo.clone());

        let mut jump_seq = cr.clone();
        jump_seq.extend(mk_frames("arms-up", 3, 0, 0, "", ""));
        jump_seq.extend(bo.clone());
        jump_seq.extend(cr.clone());
        jump_seq.extend(mk_frames("arms-up", 3, 0, 0, "", ""));
        jump_seq.extend(bo.clone());

        let mut waddle = mk_frames("look-right", 1, 0, -9, "", "");
        for u in -6..=-1 {
            let pose = if u % 2 == 0 {
                "right/down/left"
            } else {
                "right/down/right"
            };
            waddle.extend(mk_frames(pose, 2, 0, u, "", ""));
        }
        waddle.extend(mk_frames("look-right", 2, 0, 0, "", ""));
        waddle.extend(mk_frames("default", 2, 0, 0, "", ""));
        waddle.extend(ts.clone());

        let mut look = mk_frames("look-right", 5, 0, 0, "", "");
        look.extend(mk_frames("look-left", 5, 0, 0, "", ""));
        look.extend(bo.clone());

        let mut celebrate = jump_seq.clone();
        celebrate.extend(mk_frames("default", 3, 1, 0, "", ""));

        let mut skip = Vec::new();
        skip.extend(mk_frames("default", 1, 1, -9, "", ""));
        skip.extend(mk_frames("arms-up", 2, 0, -6, "", ""));
        skip.extend(mk_frames("default", 1, 0, -6, "", ""));
        skip.extend(mk_frames("default", 1, 1, -6, "", ""));
        skip.extend(mk_frames("arms-up", 2, 0, -3, "", ""));
        skip.extend(mk_frames("default", 1, 0, -3, "", ""));
        skip.extend(mk_frames("default", 1, 1, -3, "", ""));
        skip.extend(mk_frames("arms-up", 2, 0, 0, "", ""));
        skip.extend(cr.clone());
        skip.extend(bo.clone());

        let mut spin = mk_frames("look-left", 2, 0, 0, "", "");
        spin.extend(mk_frames("look-right", 2, 0, 0, "", ""));
        spin.extend(mk_frames("look-left", 2, 0, 0, "", ""));
        spin.extend(mk_frames("arms-up", 3, 0, 0, "", ""));
        spin.extend(bo.clone());

        let mut peekaboo = mk_frames("default", 1, 3, 0, "", "");
        peekaboo.extend(mk_frames("default", 3, 2, 0, "", ""));
        peekaboo.extend(mk_frames("look-right", 3, 2, 0, "", ""));
        peekaboo.extend(mk_frames("look-left", 3, 2, 0, "", ""));
        peekaboo.extend(mk_frames("default", 2, 2, 0, "", ""));
        peekaboo.extend(mk_frames("default", 1, 1, 0, "", ""));
        peekaboo.extend(mk_frames("arms-up", 4, 0, 0, "", ""));
        peekaboo.extend(mk_frames("default", 2, 0, 0, "", ""));
        peekaboo.extend(ts.clone());

        let mut drop_seq = mk_frames("arms-up", 1, -3, 0, "", "");
        drop_seq.extend(mk_frames("arms-up", 2, -2, 0, "", ""));
        drop_seq.extend(mk_frames("arms-up", 2, -1, 0, "", ""));
        drop_seq.extend(mk_frames("arms-up", 1, 0, 0, "", ""));
        drop_seq.extend(cr.clone());
        drop_seq.extend(mk_frames("default", 3, 0, 0, "", ""));
        drop_seq.extend(ts.clone());

        let mut wink = mk_frames("wink/down/both", 5, 0, 0, "", "");
        wink.extend(bo.clone());

        let mut boop = mk_frames("closed/down/both", 1, 1, 0, "dot", "");
        boop.extend(mk_frames("closed/down/both", 2, 1, 0, "wave", ""));
        boop.extend(mk_frames("look-left", 4, 0, 0, "", ""));
        boop.extend(mk_frames("default", 2, 0, 0, "", ""));
        boop.extend(ts.clone());

        let mut tap = mk_frames("open/down/left", 2, 0, 0, "", "");
        tap.extend(mk_frames("open/down/right", 2, 0, 0, "", ""));
        tap.extend(mk_frames("open/down/left", 2, 0, 0, "", ""));
        tap.extend(mk_frames("open/down/right", 2, 0, 0, "", ""));
        tap.extend(mk_frames("arms-up", 3, 0, 0, "", ""));
        tap.extend(bo.clone());

        let mut sneeze = mk_frames("closed/up/both", 4, 0, 0, "", "");
        sneeze.extend(mk_frames("closed/down/both", 2, 1, 0, "wave", ""));
        sneeze.extend(mk_frames("closed/down/both", 2, 0, 0, "", ""));
        sneeze.extend(mk_frames("default", 2, 0, 0, "", ""));
        sneeze.extend(ts.clone());

        let mut turn = clawd_turn(&["right-12", "right-30", "right-55", "right-75", "edge"], "");
        turn.extend(clawd_turn(&["back-105", "back-125", "back-150", "back", "back"], ""));
        turn.extend(clawd_turn(&["back-150", "back-125", "back-105", "edge"], ""));
        turn.extend(clawd_turn(&["left-75", "left-55", "left-30", "left-12"], ""));
        turn.extend(bo.clone());

        let mut coin_hop = mk_frames("default", 2, 1, 0, "", "");
        coin_hop.extend(mk_frames("arms-up", 1, 0, 0, "", "wide"));
        coin_hop.extend(clawd_turn(&["right-55", "edge", "back-125", "back"], "narrow"));
        coin_hop.extend(clawd_turn(&["back-125", "edge", "left-55"], "narrow"));
        coin_hop.extend(mk_frames("arms-up", 1, 0, 0, "", "wide"));
        coin_hop.extend(cr);
        coin_hop.extend(bo);

        vec![
            ("jump", jump_seq),
            ("look", look),
            ("celebrate", celebrate),
            ("skip", skip),
            ("spin", spin),
            ("peekaboo", peekaboo),
            ("drop", drop_seq),
            ("waddle", waddle),
            ("wink", wink),
            ("boop", boop),
            ("tap", tap),
            ("sneeze", sneeze),
            ("turn", turn),
            ("coin-hop", coin_hop),
        ]
    })
}

pub fn click_acts() -> Vec<&'static str> {
    clawd_seqs()
        .iter()
        .filter(|(id, seq)| *id != "celebrate" && seq.first().map(|s| s.x == 0).unwrap_or(false))
        .map(|(id, _)| *id)
        .collect()
}

#[allow(dead_code)]
pub fn all_act_names() -> Vec<&'static str> {
    let mut out = vec!["wave", "stretch", "yawn", "stumble", "soul", "burrow", "unburrow", "stir"];
    for (id, _) in clawd_seqs() {
        out.push(*id);
    }
    out
}

fn act_len(name: &str) -> usize {
    match name {
        "wave" => 24,
        "stretch" => 22,
        "yawn" => 22,
        "stumble" => 20,
        "soul" => 66,
        "burrow" => 30,
        "unburrow" => 28,
        "stir" => 22,
        other => clawd_seqs()
            .iter()
            .find(|(k, _)| *k == other)
            .map(|(_, v)| v.len())
            .unwrap_or(1),
    }
}

pub fn build_mascot_grid(app_id: &str, f: &MascotFrame, tick: u64) -> [[u8; 12]; 18] {
    let mut g = [[0u8; 12]; 18];
    if app_id == "claude" {
        let mut paint = |glyphs: &str, col: usize, row: usize, mode: &str| {
            for (i, c) in glyphs.chars().enumerate() {
                let fg = if mode == "lid" { 3 } else { 1 };
                let bg = match mode {
                    "eyes" => 3,
                    "lid" => 1,
                    _ => 0,
                };
                for sy in 0..4usize {
                    for sx in 0..2usize {
                        let on = if c == '▂' {
                            sy == 3
                        } else {
                            let bit = (if sy < 2 { 1 } else { 4 }) * (if sx > 0 { 2 } else { 1 });
                            (quad_bits(c) & bit) != 0
                        };
                        let v = if on { fg } else { bg };
                        let gx = 2 * (col + i) + sx;
                        let gy = 4 * row + sy;
                        if v != 0 && gx < 18 && gy < 12 {
                            g[gx][gy] = v;
                        }
                    }
                }
            }
        };

        if !f.facing.is_empty() {
            if let Some(rows) = clawd_facing(f.facing) {
                for (r, (s, from, to)) in rows.iter().enumerate() {
                    let chars: Vec<char> = s.chars().collect();
                    let p1: String = chars[..*from].iter().collect();
                    let p2: String = chars[*from..*to].iter().collect();
                    let p3: String = chars[*to..].iter().collect();
                    paint(&p1, 0, r, "");
                    paint(&p2, *from, r, "eyes");
                    paint(&p3, *to, r, "");
                }
                return g;
            }
        }

        let (r1l, r1r, r2l, r2r) = clawd_arms(f.arms);
        paint(r1l, 0, 0, "");
        paint("██████", 2, 0, "eyes");
        paint(r1r, 8, 0, "");
        paint(r2l, 0, 1, "");
        paint("█████", 2, 1, "eyes");
        paint(r2r, 7, 1, "");
        paint(clawd_feet(f.feet), 0, 2, "");

        let mut eyes = f.eyes;
        let mut shift = 0i32;
        if eyes == "open" && f.look < 0 {
            eyes = "left";
        } else if eyes == "open" && f.look > 0 {
            eyes = "right";
        } else if !matches!(eyes, "open" | "left" | "right" | "wink") {
            shift = f.look;
        }
        let sh: Vec<&str> = eye_shapes(eyes).split(';').collect();
        let ex = [4i32, 12i32];
        for k in 0..2 {
            let spec = sh[k.min(sh.len() - 1)];
            for pt in spec.split(' ') {
                if let Some((dxs, dys)) = pt.split_once(',') {
                    if let (Ok(dx), Ok(dy)) = (dxs.parse::<i32>(), dys.parse::<i32>()) {
                        let px = ex[k] + dx + shift;
                        let py = dy;
                        if (0..18).contains(&px) && (0..12).contains(&py) {
                            g[px as usize][py as usize] = 3;
                        }
                    }
                }
            }
        }
        if matches!(eyes, "yawn" | "gasp") {
            for x in 8..=10 {
                g[x][4] = 3;
                g[x][5] = 3;
            }
        }
        return g;
    }

    fn fill_rect(g: &mut [[u8; 12]; 18], x0: i32, y0: i32, rw: i32, rh: i32, val: u8) {
        for rx in x0..(x0 + rw) {
            for ry in y0..(y0 + rh) {
                if (0..18).contains(&rx) && (0..12).contains(&ry) {
                    g[rx as usize][ry as usize] = val;
                }
            }
        }
    }

    let look = f.look;
    let eyes = f.eyes;
    match app_id {
        "codex" => {
            fill_rect(&mut g, 8, 0, 2, 1, 4);
            let led_x = 8 + if tick % 14 < 7 { 0 } else { 1 };
            fill_rect(&mut g, led_x, 0, 1, 1, 3);
            fill_rect(&mut g, 4, 0, 10, 1, 1);
            fill_rect(&mut g, 3, 1, 12, 7, 1);
            fill_rect(&mut g, 4, 2, 10, 5, 2);
            match f.arms {
                "up" => {
                    fill_rect(&mut g, 1, 2, 2, 2, 1);
                    fill_rect(&mut g, 15, 2, 2, 2, 1);
                }
                "right" => {
                    fill_rect(&mut g, 1, 5, 2, 2, 1);
                    fill_rect(&mut g, 15, 2, 2, 2, 1);
                }
                _ => {
                    fill_rect(&mut g, 1, 5, 2, 2, 1);
                    fill_rect(&mut g, 15, 5, 2, 2, 1);
                }
            }
            match eyes {
                "closed" | "blink" => fill_rect(&mut g, 6, 4, 6, 1, 3),
                "x" | "gasp" => {
                    for &(px, py) in &[(6, 3), (8, 3), (7, 4), (6, 5), (8, 5), (10, 3), (12, 3), (11, 4), (10, 5), (12, 5)] {
                        g[px][py] = 3;
                    }
                }
                "happy" => {
                    for &(px, py) in &[(6, 4), (7, 3), (8, 4), (10, 4), (11, 3), (12, 4)] {
                        g[px][py] = 3;
                    }
                }
                _ => {
                    fill_rect(&mut g, 6 + look, 3, 2, 2, 3);
                    fill_rect(&mut g, 11 + look, 3, 2, 2, 3);
                }
            }
            if f.feet != "right" {
                fill_rect(&mut g, 5, 8, 2, 2, 4);
            }
            if f.feet != "left" {
                fill_rect(&mut g, 11, 8, 2, 2, 4);
            }
        }
        "antigravity" => {
            fill_rect(&mut g, 4, 0, 10, 7, 1);
            fill_rect(&mut g, 3, 1, 12, 5, 1);
            fill_rect(&mut g, 5, 2, 8, 4, 2);
            if f.arms == "up" {
                fill_rect(&mut g, 1, 2, 2, 3, 4);
                fill_rect(&mut g, 15, 2, 2, 3, 4);
            } else {
                fill_rect(&mut g, 2, 4, 2, 3, 4);
                fill_rect(&mut g, 14, 4, 2, 3, 4);
            }
            fill_rect(&mut g, 5, 7, 8, 2, 1);
            match eyes {
                "closed" | "blink" => {
                    fill_rect(&mut g, 6, 4, 2, 1, 3);
                    fill_rect(&mut g, 10, 4, 2, 1, 3);
                }
                "x" | "gasp" => {
                    for &(px, py) in &[(6, 3), (7, 4), (6, 5), (11, 3), (10, 4), (11, 5)] {
                        g[px][py] = 3;
                    }
                }
                "happy" => {
                    for &(px, py) in &[(6, 4), (7, 3), (8, 4), (10, 4), (11, 3), (12, 4)] {
                        g[px][py] = 3;
                    }
                }
                _ => {
                    fill_rect(&mut g, 6 + look, 3, 2, 2, 3);
                    fill_rect(&mut g, 10 + look, 3, 2, 2, 3);
                }
            }
            if !f.flip {
                let pulse = if tick % 8 < 4 { 0 } else { 1 };
                fill_rect(&mut g, 5 + pulse, 10, 8 - 2 * pulse, 1, 3);
            } else {
                fill_rect(&mut g, 6, 9, 2, 1, 4);
                fill_rect(&mut g, 10, 9, 2, 1, 4);
            }
        }
        _ => {
            fill_rect(&mut g, 4, 0, 2, 2, 4);
            fill_rect(&mut g, 12, 0, 2, 2, 4);
            fill_rect(&mut g, 7, 1, 4, 1, 1);
            fill_rect(&mut g, 3, 2, 12, 7, 1);
            fill_rect(&mut g, 5, 3, 8, 4, 2);
            match f.arms {
                "up" => {
                    fill_rect(&mut g, 1, 1, 2, 4, 4);
                    fill_rect(&mut g, 15, 1, 2, 4, 4);
                }
                "right" => {
                    fill_rect(&mut g, 1, 4, 2, 4, 4);
                    fill_rect(&mut g, 15, 1, 2, 4, 4);
                }
                _ => {
                    fill_rect(&mut g, 1, 4, 2, 4, 4);
                    fill_rect(&mut g, 15, 4, 2, 4, 4);
                }
            }
            match eyes {
                "closed" | "blink" => {
                    fill_rect(&mut g, 6, 5, 2, 1, 3);
                    fill_rect(&mut g, 10, 5, 2, 1, 3);
                }
                "x" | "gasp" => {
                    for &(px, py) in &[(6, 4), (7, 5), (11, 4), (10, 5)] {
                        g[px][py] = 3;
                    }
                }
                _ => {
                    fill_rect(&mut g, 6 + look, 4, 2, 2, 3);
                    fill_rect(&mut g, 10 + look, 4, 2, 2, 3);
                }
            }
            if f.feet != "right" {
                fill_rect(&mut g, 4, 9, 3, 1, 4);
            }
            if f.feet != "left" {
                fill_rect(&mut g, 11, 9, 3, 1, 4);
            }
        }
    }
    g
}

#[derive(Clone, Debug, Default)]
pub struct RenderedMascot {
    pub body: (Color, Vec<PixelRect>),
    pub visor: (Color, Vec<PixelRect>),
    pub eyes: (Color, Vec<PixelRect>),
    pub accent: (Color, Vec<PixelRect>),
    pub fx: Vec<PixelRect>,
    pub sand: Vec<PixelRect>,
    pub skin_layers: Vec<(Color, Vec<PixelRect>)>,
}

pub fn render_mascot_frame(
    app_id: &str,
    f: &MascotFrame,
    skin: &Skin,
    tick: u64,
    px_w: f32,
    px_h: f32,
) -> RenderedMascot {
    let g = build_mascot_grid(app_id, f, tick);
    let pal = default_palette(app_id);
    let body_col = skin.body.unwrap_or(pal.body);
    let visor_col = skin.visor.unwrap_or(pal.visor);
    let eyes_col = skin.eyes.unwrap_or(pal.eyes);
    let accent_col = skin.accent.unwrap_or(pal.accent);

    let mut body = Vec::new();
    let mut visor = Vec::new();
    let mut eyes = Vec::new();
    let mut accent = Vec::new();
    let mut fx = Vec::new();
    let mut sand = Vec::new();

    let oy = 4 * f.off + f.dig;
    let ox = 2 * f.x;
    let lim = if f.dig > 0 { 10 } else { 12 };

    for y in 0..12i32 {
        let sy = if f.flip {
            if y >= 10 {
                continue;
            }
            9 - y
        } else {
            y
        };
        let yy = sy + oy;
        if yy < 0 || yy >= lim {
            continue;
        }
        let mut x = 0i32;
        while x < 18 {
            let c = g[x as usize][y as usize];
            if c == 0 {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < 18 && g[x as usize][y as usize] == c {
                x += 1;
            }
            let l = (x0 + ox).max(0);
            let rr = (x + ox).min(18);
            if rr <= l {
                continue;
            }
            let rect = PixelRect {
                x: l as f32 * px_w,
                y: yy as f32 * px_h,
                w: (rr - l) as f32 * px_w,
                h: px_h,
            };
            match c {
                1 => body.push(rect),
                2 => visor.push(rect),
                3 => eyes.push(rect),
                4 => accent.push(rect),
                _ => {}
            }
        }
    }

    if !f.poof.is_empty() && f.off > 0 {
        for &cx in &[0.0f32, 16.0f32] {
            let pts: &[(f32, f32, f32, f32)] = if f.poof == "dot" {
                &[(0.6, 9.4, 0.8, 0.9)]
            } else {
                &[(0.0, 9.6, 0.7, 0.6), (0.7, 9.1, 0.6, 0.6), (1.3, 9.6, 0.7, 0.6)]
            };
            for &(px, py, pw, ph) in pts {
                fx.push(PixelRect {
                    x: (cx + px) * px_w,
                    y: py * px_h,
                    w: pw * px_w,
                    h: ph * px_h,
                });
            }
        }
    }

    if !f.shadow.is_empty() {
        let (sc, sw) = if f.shadow == "wide" { (6.0, 6.0) } else { (8.0, 2.0) };
        fx.push(PixelRect {
            x: sc * px_w,
            y: 11.5 * px_h,
            w: sw * px_w,
            h: 0.5 * px_h,
        });
    }

    let mut add_sand = |sx: f32, sy: f32, sw: f32, sh: f32| {
        sand.push(PixelRect {
            x: sx * px_w,
            y: sy * px_h,
            w: sw * px_w,
            h: sh * px_h,
        });
    };
    if f.dig >= 1 {
        add_sand(-2.0, 9.0, 22.0, 1.0);
    }
    if f.dig >= 2 {
        add_sand(-1.0, 8.0, 20.0, 1.0);
    }
    if f.dig >= 3 {
        add_sand(-1.0, 7.0, 2.0, 1.0);
        add_sand(17.0, 7.0, 2.0, 1.0);
    }
    if f.spray > 0 {
        let s = f.spray as f32;
        for k in [0.0f32, 1.0f32] {
            let d = s + 2.0 * k;
            let sx = 1.5 + 0.9 * d;
            let sy = 8.0 - 0.9 * d * (5.0 - d) / 2.0;
            add_sand(-sx, sy, 0.8, 0.8);
            add_sand(17.2 + sx, sy, 0.8, 0.8);
        }
    }

    let mut skin_layers = Vec::new();
    if !f.flip && !skin.layers.is_empty() {
        for layer in &skin.layers {
            let mut rects = Vec::new();
            for &(lx, ly) in &layer.px {
                let px = lx + ox;
                let py = ly;
                if py >= 0 && !f.facing.is_empty() {
                    continue;
                }
                let yy = py + oy;
                if !(0..18).contains(&px) || yy >= lim {
                    continue;
                }
                rects.push(PixelRect {
                    x: px as f32 * px_w,
                    y: yy as f32 * px_h,
                    w: px_w,
                    h: px_h,
                });
            }
            if !rects.is_empty() {
                skin_layers.push((layer.color, rects));
            }
        }
    }

    RenderedMascot {
        body: (body_col, body),
        visor: (visor_col, visor),
        eyes: (eyes_col, eyes),
        accent: (accent_col, accent),
        fx,
        sand,
        skin_layers,
    }
}

pub fn soul_rects(h: f32, t: i32) -> Vec<PixelRect> {
    const SOUL_PX: f32 = 1.4;
    const SOUL_ART: &[&str] = &[
        "..########..",
        "..#.####.#..",
        "############",
        "..########..",
        "...######...",
        "....####....",
        ".....##.....",
    ];
    let mut out = Vec::new();
    let p = SOUL_PX;
    let sway = 2.5 * (t as f32 / 4.0).sin();
    let n = (h / p).floor() as i32;
    for i in 0..n {
        let k = i as f32 / n.max(1) as f32;
        let dx = sway * k + 1.2 * (t as f32 / 2.0 + i as f32 * 0.7).sin() * (k * std::f32::consts::PI).sin();
        let rx = (dx / p).round() * p - p / 2.0;
        out.push(PixelRect {
            x: rx,
            y: -((i + 1) as f32) * p,
            w: p,
            h: p,
        });
    }
    let top = -h - SOUL_ART.len() as f32 * p;
    let x0 = (sway / p).round() * p - 6.0 * p;
    for (y, row) in SOUL_ART.iter().enumerate() {
        let bytes = row.as_bytes();
        let mut x = 0;
        while x < bytes.len() {
            if bytes[x] != b'#' {
                x += 1;
                continue;
            }
            let a = x;
            while x < bytes.len() && bytes[x] == b'#' {
                x += 1;
            }
            out.push(PixelRect {
                x: x0 + a as f32 * p,
                y: top + y as f32 * p,
                w: (x - a) as f32 * p,
                h: p,
            });
        }
    }
    out
}

#[derive(Clone, Debug)]
struct ConfettiPiece {
    x: f32,
    y: f32,
    v: f32,
    d: f32,
    color: Color,
}

#[derive(Clone, Debug)]
struct AppReactionTrack {
    busy: u32,
    waiting: u32,
    last_reset: Option<DateTime<Local>>,
    last_pct: Option<f64>,
}

pub struct MascotInput<'a> {
    pub app_id: &'a str,
    pub pct: f64,
    pub busy: u32,
    pub waiting: u32,
    pub active: bool,
    pub reset_at: Option<DateTime<Local>>,
    pub spark_colors: &'a [String],
    pub crit_percent: f64,
    pub mascots_rest_when_idle: bool,
    pub area_width: f32,
    pub mouse_over_card: bool,
    pub mouse_x_in_area: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct MascotVisualState {
    pub x: f32,
    pub lift: f32,
    pub frame: MascotFrame,
    pub halves: u8,
    pub bubble: String,
    pub zzz: Option<(f32, f32, f32, f32)>, // (x, bottom_y, font_size, alpha)
    pub sweat: Option<(f32, f32, f32)>,    // (rel_x, rel_top_y, alpha)
    pub dust: Vec<(f32, f32, f32)>,        // (x, bottom_y, alpha)
    pub confetti: Vec<(f32, f32, Color)>,  // (x, bottom_y, color)
    pub love: Option<(f32, f32, f32)>,     // (x, bottom_y, alpha)
    pub soul: Vec<PixelRect>,
    pub orbits: Vec<(f32, f32, Color)>,    // (x, bottom_y, color)
    pub tag: String,
}

pub struct MascotEngine {
    pub x: f32,
    pub dir: i32,
    pub target: Option<f32>,
    pub look: i32,
    pub tick: u64,
    pub blink_at: u64,
    pub mood: &'static str,
    pub cur: &'static str,
    pub crit: bool,
    pub idle_since: Instant,
    pub act: Option<&'static str>,
    pub act_t: usize,
    pub force_mood: Option<&'static str>,
    pub love_t: i32,
    pub note_t: i32,
    pub conf_t: i32,
    pub buried: bool,
    last_pet_act: Option<&'static str>,
    pet_index: usize,
    confetti: Vec<ConfettiPiece>,
    rng_state: u64,
    tracks: HashMap<String, AppReactionTrack>,
}

impl MascotEngine {
    pub fn new() -> Self {
        let cols = [
            Color::rgb(0xF8, 0x71, 0x71),
            Color::rgb(0xFB, 0xBF, 0x24),
            Color::rgb(0x4A, 0xDE, 0x80),
            Color::rgb(0x60, 0xA5, 0xFA),
            Color::rgb(0xA7, 0x8B, 0xFA),
            Color::rgb(0xD7, 0x77, 0x57),
        ];
        let confetti = (0..12)
            .map(|i| ConfettiPiece {
                x: 0.0,
                y: 0.0,
                v: 0.0,
                d: 0.0,
                color: cols[i % cols.len()],
            })
            .collect();
        Self {
            x: 40.0,
            dir: 1,
            target: None,
            look: 0,
            tick: 0,
            blink_at: 30,
            mood: "idle",
            cur: "idle",
            crit: false,
            idle_since: Instant::now(),
            act: None,
            act_t: 0,
            force_mood: None,
            love_t: -1,
            note_t: -1,
            conf_t: -1,
            buried: false,
            last_pet_act: None,
            pet_index: 0,
            confetti,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            tracks: HashMap::new(),
        }
    }

    fn next_u32(&mut self) -> u32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.rng_state >> 32) as u32
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() as f64 / (u32::MAX as f64 + 1.0)) as f32
    }

    fn next_range(&mut self, max_excl: usize) -> usize {
        if max_excl <= 1 {
            0
        } else {
            (self.next_u32() as usize) % max_excl
        }
    }

    pub fn start_confetti(&mut self) {
        let base_x = self.x;
        let mut pieces = std::mem::take(&mut self.confetti);
        for c in &mut pieces {
            c.x = base_x - 10.0 + self.next_f32() * (MASCOT_W + 20.0);
            c.y = 34.0 + self.next_f32() * 10.0;
            c.v = 0.9 + self.next_f32() * 1.1;
            c.d = (self.next_f32() - 0.5) * 0.8;
        }
        self.confetti = pieces;
        self.conf_t = 0;
    }

    pub fn start_act(&mut self, name: &'static str) {
        self.act = Some(name);
        self.act_t = 0;
        if name == "celebrate" {
            self.start_confetti();
        }
    }

    pub fn click(&mut self, pet_order: &str) {
        let eff_mood = self.force_mood.unwrap_or(self.mood);
        if eff_mood == "dead" {
            if self.act.is_none() {
                self.start_act("soul");
            }
            return;
        }
        self.love_t = 0;
        if self.buried && eff_mood == "sleep" {
            if self.act.is_none() {
                self.start_act("stir");
            }
            return;
        }
        if self.act.is_some() {
            return;
        }
        let acts = click_acts();
        if acts.is_empty() {
            return;
        }
        let pick = if pet_order == "random" {
            let mut p = acts[self.next_range(acts.len())];
            if acts.len() > 1 {
                while Some(p) == self.last_pet_act {
                    p = acts[self.next_range(acts.len())];
                }
            }
            p
        } else {
            let p = acts[self.pet_index % acts.len()];
            self.pet_index = self.pet_index.wrapping_add(1);
            p
        };
        self.last_pet_act = Some(pick);
        self.start_act(pick);
    }

    fn step_reactions(&mut self, inp: &MascotInput<'_>) {
        let Some(tr) = self.tracks.get_mut(inp.app_id) else {
            self.tracks.insert(
                inp.app_id.to_string(),
                AppReactionTrack {
                    busy: inp.busy,
                    waiting: inp.waiting,
                    last_reset: inp.reset_at,
                    last_pct: Some(inp.pct),
                },
            );
            return;
        };
        let should_jump = tr.busy > 0 && inp.busy < tr.busy && inp.waiting <= tr.waiting && self.act.is_none();
        tr.busy = inp.busy;
        tr.waiting = inp.waiting;

        let mut should_celebrate = false;
        if let Some(reset) = inp.reset_at {
            if let (Some(prev_r), Some(prev_p)) = (tr.last_reset, tr.last_pct) {
                if (reset - prev_r).num_seconds() > 60 && inp.pct < prev_p {
                    should_celebrate = true;
                }
            }
            tr.last_reset = Some(reset);
            tr.last_pct = Some(inp.pct);
        }
        if should_celebrate {
            self.act = None;
            self.start_act("celebrate");
        } else if should_jump {
            self.start_act("jump");
        }
    }

    fn step_act_frame(&mut self, f: &mut MascotFrame) -> String {
        let Some(act) = self.act else {
            return String::new();
        };
        let t = self.act_t;
        let mut bubble = String::new();

        if let Some((_, seq)) = clawd_seqs().iter().find(|(k, _)| *k == act) {
            if let Some(fr) = seq.get(t) {
                f.eyes = fr.eyes;
                f.arms = fr.arms;
                f.feet = fr.feet;
                f.off = fr.off;
                f.x = fr.x;
                f.facing = fr.facing;
                f.poof = fr.poof;
                f.shadow = fr.shadow;
                f.look = 0;
                if act == "celebrate" {
                    bubble = "!".to_string();
                }
            }
        } else {
            match act {
                "wave" => {
                    f.look = 0;
                    f.eyes = "happy";
                    f.arms = if (t / 4) % 2 == 1 { "down" } else { "right" };
                }
                "stretch" => {
                    if (4..18).contains(&t) {
                        f.arms = "up";
                        f.eyes = "closed";
                        f.lift = 1.5;
                    }
                }
                "yawn" => {
                    f.look = 0;
                    f.eyes = if (3..17).contains(&t) { "yawn" } else { "closed" };
                }
                "stumble" => {
                    f.look = 0;
                    if t < 12 {
                        f.off = 1;
                        f.eyes = "closed";
                    } else {
                        f.eyes = "wide";
                    }
                }
                "soul" => {
                    const SOUL_UP: usize = 26;
                    const SOUL_BACK: usize = 48;
                    const SOUL_TOP: f32 = 20.0;
                    f.flip = true;
                    f.look = 0;
                    if t < 6 {
                        f.eyes = "x";
                        f.feet = if t % 2 == 1 { "left" } else { "right" };
                    } else if t < SOUL_BACK + 6 {
                        f.eyes = "gasp";
                        f.soul_t = t as i32;
                        if t < SOUL_UP {
                            let k = (t - 6) as f32 / (SOUL_UP - 6) as f32;
                            f.soul = SOUL_TOP * (1.0 - (1.0 - k) * (1.0 - k));
                        } else if t < SOUL_BACK {
                            f.soul = SOUL_TOP + 1.5 * ((t - SOUL_UP) as f32 / 2.5).sin();
                        } else {
                            let k = (t - SOUL_BACK) as f32 / 6.0;
                            f.soul = SOUL_TOP * (1.0 - k * k);
                        }
                    } else if t < SOUL_BACK + 9 {
                        f.eyes = "wide";
                        f.lift = 2.5;
                    } else {
                        f.eyes = "x";
                    }
                }
                "burrow" => {
                    if t < 4 {
                        f.look = if t < 2 { -1 } else { 1 };
                    } else if t < 24 {
                        f.look = 0;
                        f.eyes = "focus";
                        f.dig = BURROW_DIG.min(((t - 4) as f32 / 3.5).floor() as i32);
                        f.feet = if (t / 2) % 2 == 1 { "left" } else { "right" };
                        f.arms = if (t / 2) % 2 == 1 { "up" } else { "down" };
                        f.spray = ((t % 3) + 1) as i32;
                    } else {
                        f.look = 0;
                        f.dig = BURROW_DIG;
                        f.eyes = if t < 27 { "blink" } else { "closed" };
                    }
                }
                "unburrow" => {
                    f.look = 0;
                    if t < 3 {
                        f.dig = BURROW_DIG;
                        f.eyes = "wide";
                    } else if t < 9 {
                        f.dig = (BURROW_DIG - (t as i32 - 3)).max(0);
                        f.eyes = "wide";
                        f.arms = "up";
                        f.spray = ((t % 3) + 1) as i32;
                        if t == 8 {
                            f.lift = 2.0;
                        }
                    } else if t < 21 {
                        f.eyes = "closed";
                        f.feet = if (t / 2) % 2 == 1 { "left" } else { "right" };
                        if t < 15 {
                            f.spray = ((t % 3) + 1) as i32;
                        }
                    } else {
                        f.eyes = "blink";
                    }
                }
                "stir" => {
                    f.dig = if t < 15 { BURROW_DIG - 1 } else { BURROW_DIG };
                    if t < 3 {
                        f.eyes = "wide";
                        f.look = 0;
                    } else if t < 13 {
                        f.look = if t < 8 { -1 } else { 1 };
                    } else {
                        f.eyes = "closed";
                        f.look = 0;
                    }
                }
                _ => {}
            }
        }

        self.act_t += 1;
        if self.act_t >= act_len(act) {
            self.act = None;
        }
        bubble
    }

    pub fn step(&mut self, inp: &MascotInput<'_>) -> MascotVisualState {
        self.tick = self.tick.wrapping_add(1);
        let span = if inp.area_width > 40.0 {
            (inp.area_width - MASCOT_W - 4.0).max(10.0)
        } else {
            120.0
        };
        if self.x < 0.0 {
            self.x = span / 2.0;
        }
        if self.x > span {
            self.x = span;
        }

        let halves = heart_halves(Some(inp.pct), self.force_mood);
        let tier = health_tier(halves);
        let perky = tier.speed >= 0.9;

        self.mood = if inp.pct >= 100.0 {
            "dead"
        } else if inp.waiting > 0 {
            "wait"
        } else if inp.busy > 0 {
            "work"
        } else if inp.active {
            "idle"
        } else {
            "sleep"
        };
        self.crit = inp.pct >= inp.crit_percent;
        self.step_reactions(inp);

        if inp.mouse_over_card {
            self.idle_since = Instant::now();
        }
        let mut mood = self.force_mood.unwrap_or(self.mood);
        if mood == "idle" && self.force_mood.is_none() && self.idle_since.elapsed() >= Duration::from_secs(600) {
            mood = "doze";
        }
        if mood == "sleep" && inp.app_id == "claude" {
            if !self.buried && self.act.is_none() {
                self.buried = true;
                self.start_act("burrow");
            }
        } else if self.buried {
            self.buried = false;
            if inp.app_id == "claude" {
                self.start_act("unburrow");
            }
        }

        let mut f = MascotFrame {
            look: self.look,
            ..MascotFrame::default()
        };
        if self.cur == "work" && mood != "work" {
            self.target = None;
        }
        self.cur = mood;

        let mut bubble = String::new();
        let mut zzz = false;
        let mut can_blink = true;
        let mut dust_on = false;
        let app_busy = inp.busy > 0 || inp.waiting > 0 || self.force_mood == Some("work");
        let still = inp.mascots_rest_when_idle && !app_busy;

        if self.act.is_some() {
            bubble = self.step_act_frame(&mut f);
            can_blink = false;
        } else {
            match mood {
                "sleep" => {
                    f.dig = if inp.app_id == "claude" { BURROW_DIG } else { 0 };
                    f.eyes = "closed";
                    f.look = 0;
                    zzz = true;
                }
                "doze" => {
                    f.look = 0;
                    let p = self.tick % 70;
                    if p < 6 {
                        f.eyes = "wide";
                        if p < 2 {
                            f.lift = 1.5;
                        }
                    } else {
                        f.eyes = "blink";
                        zzz = true;
                    }
                }
                "dead" => {
                    f.flip = true;
                    f.eyes = "x";
                    f.look = 0;
                    let p = self.tick % 50;
                    if p < 6 && !still {
                        f.feet = if p % 2 == 1 { "left" } else { "right" };
                    }
                }
                "wait" => {
                    bubble = "?".to_string();
                    f.eyes = "wide";
                    let p = self.tick % 36;
                    if p < 8 {
                        let k = p as f32 / 7.0;
                        f.lift = 11.0 * k * (1.0 - k);
                        f.arms = "right";
                    }
                }
                _ => {
                    let working = mood == "work";
                    let speed = if working {
                        1.6 * tier.speed
                    } else {
                        0.6 * tier.speed
                    };
                    if working {
                        if self.target.is_none() {
                            self.target = Some(if self.dir > 0 { span } else { 0.0 });
                        }
                    } else if still {
                        self.target = None;
                    } else if self.target.is_none() {
                        if self.next_range(65) == 0 {
                            self.target = Some(self.next_f32() * span);
                        } else if self.next_range(45) == 0 {
                            self.look = (self.next_range(3) as i32) - 1;
                        } else if self.next_range(360) == 0 {
                            let choices = ["wave", "stretch", "look"];
                            let pick = choices[self.next_range(3)];
                            self.start_act(pick);
                        }
                    }

                    let mut walking = false;
                    if let Some(tgt) = self.target {
                        let d = tgt - self.x;
                        if d.abs() <= speed {
                            self.x = tgt;
                            self.target = None;
                            if working {
                                self.dir = -self.dir;
                            }
                        } else {
                            self.dir = if d >= 0.0 { 1 } else { -1 };
                            self.x += speed * self.dir as f32;
                            self.look = self.dir;
                            walking = true;
                        }
                    } else if self.crit && !still {
                        self.look = if (self.tick / 5) % 2 == 1 { -1 } else { 1 };
                    } else if inp.mouse_over_card && !still {
                        if let Some(mx) = inp.mouse_x_in_area {
                            let cx = self.x + MASCOT_W / 2.0;
                            self.look = if mx > cx + 10.0 {
                                1
                            } else if mx < cx - 10.0 {
                                -1
                            } else {
                                0
                            };
                        }
                    }

                    if walking {
                        let step = if working { 2 } else { 3 };
                        f.feet = if (self.tick / step) % 2 == 1 { "left" } else { "right" };
                        if working {
                            if f.feet == "left" && perky {
                                f.lift = 1.0;
                            }
                            dust_on = true;
                        } else if perky && self.note_t < 0 && self.next_range(80) == 0 {
                            self.note_t = 0;
                        }
                    }
                    f.look = self.look;
                    if working {
                        f.eyes = "focus";
                    } else if let Some(eo) = tier.eyes_override {
                        f.eyes = eo;
                    }
                }
            }
        }

        if inp.app_id == "antigravity" && !f.flip && mood != "dead" {
            let bob = if still && self.act.is_none() {
                0.0
            } else {
                1.8 * (self.tick as f32 / 5.5).sin()
            };
            f.lift += 2.2 + bob;
        }

        if self.love_t >= 0 && self.act.is_none() && f.eyes == "open" {
            f.eyes = "happy";
        }
        if self.note_t >= 0 {
            if bubble.is_empty() && mood == "idle" {
                bubble = "\u{266A}".to_string();
            }
            self.note_t += 1;
            if self.note_t >= 30 {
                self.note_t = -1;
            }
        }
        if can_blink && f.eyes == "open" && self.tick >= self.blink_at {
            f.eyes = "blink";
            if self.tick >= self.blink_at + 1 {
                self.blink_at = self.tick + 25 + self.next_range(40) as u64;
            }
        }

        let mut orbits = Vec::new();
        if inp.app_id == "openchamber" && !f.flip && mood != "sleep" {
            let default_sparks = [
                Color::rgb(0xD7, 0x77, 0x57),
                Color::rgb(0x34, 0xD3, 0x99),
                Color::rgb(0xA7, 0x8B, 0xFA),
            ];
            let count = if inp.spark_colors.is_empty() {
                default_sparks.len()
            } else {
                inp.spark_colors.len()
            };
            for si in 0..count {
                let col = if inp.spark_colors.is_empty() {
                    default_sparks[si]
                } else {
                    parse_hex_or(&inp.spark_colors[si], default_sparks[si % 3])
                };
                let ang = self.tick as f32 / 4.2 + si as f32 * (std::f32::consts::TAU / count.max(1) as f32);
                orbits.push((
                    self.x + 17.0 + ang.cos() * 16.0,
                    10.0 + f.lift + ang.sin() * 5.0,
                    col,
                ));
            }
        }

        let zzz_vis = if zzz {
            let p = (self.tick % 28) as f32 / 28.0;
            Some((
                self.x + 28.0 + 3.0 * (p * std::f32::consts::TAU).sin(),
                (if f.dig > 0 { 9.0 } else { 18.0 }) + 13.0 * p,
                7.0 + 4.0 * p,
                1.0 - p,
            ))
        } else {
            None
        };

        let sweat = if (self.crit || tier.sweat) && !matches!(mood, "sleep" | "dead") {
            let p = (self.tick % 20) as f32 / 20.0;
            Some((
                if f.look < 0 { 31.0 } else { 2.0 },
                -2.0 + 6.0 * p,
                1.0 - p,
            ))
        } else {
            None
        };

        let mut dust = Vec::new();
        if dust_on {
            for i in 0..3 {
                let p = ((self.tick + i as u64 * 3) % 9) as f32 / 9.0;
                let dx = if self.dir > 0 {
                    4.0 - 8.0 * p - 2.0 * i as f32
                } else {
                    MASCOT_W - 6.0 + 8.0 * p + 2.0 * i as f32
                };
                dust.push((self.x + dx, 4.0 * p, 0.7 * (1.0 - p)));
            }
        }

        let mut confetti = Vec::new();
        if self.conf_t >= 0 {
            for c in &mut self.confetti {
                c.y -= c.v;
                c.x += c.d;
                if c.y > 0.0 {
                    confetti.push((c.x, c.y, c.color));
                }
            }
            self.conf_t += 1;
            if self.conf_t >= 42 {
                self.conf_t = -1;
            }
        }

        let love = if self.love_t >= 0 {
            let k = self.love_t as f32 / 20.0;
            let pos = (
                self.x + MASCOT_W / 2.0 - 5.0 + 2.0 * (k * 6.0).sin(),
                23.0 + f.lift + 14.0 * k,
                1.0 - k,
            );
            self.love_t += 1;
            if self.love_t >= 20 {
                self.love_t = -1;
            }
            Some(pos)
        } else {
            None
        };

        let soul = if f.soul > 0.5 {
            soul_rects(f.soul, f.soul_t)
        } else {
            Vec::new()
        };

        let tag = if let Some(fm) = self.force_mood {
            format!("dev · {}", fm)
        } else if let Some(a) = self.act {
            a.to_string()
        } else {
            String::new()
        };

        MascotVisualState {
            x: self.x.round(),
            lift: f.lift,
            frame: f,
            halves,
            bubble,
            zzz: zzz_vis,
            sweat,
            dust,
            confetti,
            love,
            soul,
            orbits,
            tag,
        }
    }
}
