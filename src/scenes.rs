// The animated themes, ported from clawd-usage-winwidget (MIT): lib/halloween.ps1,
// christmas.ps1, cyberpunk.ps1, space.ps1 and ocean.ps1. Each scene draws on three
// layers: the backdrop behind the whole card, the sky row, and (for the two midnight
// secrets) a layer above the content. Pixel art is kept as letters, as in the original.

use std::collections::HashMap;

use chrono::{Local, NaiveDate, Timelike};

use crate::theme::Color;

/// One drawing step; layers are drawn in order.
#[derive(Clone, Debug)]
pub enum Op {
    Rect(f32, f32, f32, f32, Color),
    Glow(f32, f32, f32, f32, Color), // cx, cy, rx, ry
    Poly(Vec<(f32, f32)>, Color),
    Ring(f32, f32, f32, Color), // cx, cy, r
    Line(f32, f32, f32, f32, f32, Color), // x1, y1, x2, y2, thickness
    Text(String, f32, f32, f32, f32, Color, bool), // text, x, y, w, size, colour, mono
}

#[derive(Clone, Debug, Default)]
pub struct SceneFrame {
    pub back: Vec<Op>,
    pub sky: Vec<Op>,
    pub top: Vec<Op>,
    pub mascot_act: Option<&'static str>,
    /// The Cyberpunk secret: how far the card's text crumbles into junk (0 - not at all)
    pub haywire: f32,
    /// ... whether Clawd shows as the Netrunner right now
    pub jack: bool,
    /// ... how far it has got (-1 - not playing): Clawd is woken up at 12
    pub relic_k: i32,
}

/// "#AARRGGBB" or "#RRGGBB"
pub fn hx(s: &str) -> Color {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0);
    if h.len() == 6 {
        Color::argb(0xFF, (v >> 16) as u8, (v >> 8) as u8, v as u8)
    } else {
        Color::argb((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
}

fn fade(c: Color, k: f32) -> Color {
    c.with_alpha((c.a as f32 * k.clamp(0.0, 1.0)).round() as u8)
}

/// A glow as the original's New-Glow: the colour at `opacity` in the middle, fading out.
fn glow(ops: &mut Vec<Op>, cx: f32, cy: f32, rx: f32, ry: f32, hex: &str, opacity: f32) {
    let c = hx(hex);
    ops.push(Op::Glow(cx, cy, rx, ry, c.with_alpha((opacity.clamp(0.0, 1.0) * 255.0) as u8)));
}

/// Pixel art as horizontal runs of one letter, drawn at any size and colour map.
pub struct Sprite {
    pub w: usize,
    pub h: usize,
    runs: Vec<(u8, u16, u16, u16)>, // letter, row, col, len
}

impl Sprite {
    pub fn new<S: AsRef<str>>(art: &[S]) -> Self {
        let mut runs = Vec::new();
        let mut w = 0;
        for (r, line) in art.iter().enumerate() {
            let b = line.as_ref().as_bytes();
            w = w.max(b.len());
            let mut i = 0;
            while i < b.len() {
                let ch = b[i];
                let mut j = i + 1;
                while j < b.len() && b[j] == ch {
                    j += 1;
                }
                if ch != b'.' {
                    runs.push((ch, r as u16, i as u16, (j - i) as u16));
                }
                i = j;
            }
        }
        Sprite { w, h: art.len(), runs }
    }

    pub fn draw(&self, ops: &mut Vec<Op>, x: f32, y: f32, px: f32, cols: &[(u8, Color)], alpha: f32) {
        self.draw_xy(ops, x, y, px, px, 0.0, cols, alpha);
    }

    /// With separate pixel width and height, and a skew: each row shifted by `skew`
    /// times its height above the sprite's bottom (kelp swaying).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_xy(&self, ops: &mut Vec<Op>, x: f32, y: f32, pw: f32, ph: f32, skew: f32, cols: &[(u8, Color)], alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        for &(ch, r, c, n) in &self.runs {
            if let Some((_, col)) = cols.iter().find(|(k, _)| *k == ch) {
                let dx = skew * (r as f32 * ph - self.h as f32 * ph);
                ops.push(Op::Rect(x + c as f32 * pw + dx, y + r as f32 * ph, n as f32 * pw, ph, fade(*col, alpha)));
            }
        }
    }
}

fn cols(list: &[(char, &str)]) -> Vec<(u8, Color)> {
    list.iter().map(|(k, h)| (*k as u8, hx(h))).collect()
}

/// Seeded randomness, so each start looks a little different.
struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as u32 as f64 / (1u64 << 31) as f64) as f32
    }
    fn n(&mut self, max: u32) -> u32 {
        ((self.f() * max as f32) as u32).min(max.saturating_sub(1))
    }
}

// ----------------------------------------------------------------- halloween ----

const SPOOK_PX: f32 = 1.6;
const SCARE_LEN: i32 = 70;

struct Bat {
    x: Option<f32>,
    y: f32,
    v: f32,
    amp: f32,
    ph: f32,
    first: bool,
}

struct Halloween {
    fog_ph: [f32; 4],
    wisps: Vec<[f32; 4]>, // fx, fy, ph, v
    bats: Vec<Bat>,
    spider_t: i32,
    ghost: Option<f32>,
    gy: f32,
    wait: i32,
    scare: i32,
    night: Option<NaiveDate>,
    pumpkin_ph: [f32; 2],
    web: Sprite,
    spider: Sprite,
    bat_up: Sprite,
    bat_down: Sprite,
    ghost_hem: [Sprite; 2],
    moon: Sprite,
    tree: Sprite,
    tombs: Vec<(Sprite, f32, f32)>, // sprite, fx, height in pixels
    pumpkin: Sprite,
    ground: Sprite,
    face: Sprite,
}

impl Halloween {
    fn new(r: &mut Rng) -> Self {
        let mut ground = vec![String::new(), String::new(), String::new()];
        for _ in 0..170 {
            ground[0].push(if r.n(5) == 0 { 'g' } else { '.' });
            ground[1].push(if r.n(3) == 0 { 'g' } else { 'd' });
            ground[2].push('d');
        }
        let ghost_body = ["...wwwww...", ".wwwwwwwww.", "wwwwwwwwwww", "wwkkwwwkkww", "wwkkwwwkkww", "wwwwwwwwwww",
                          "wwwwwkwwwww", "wwwwkkkwwww", "wwwwwkwwwww", "wwwwwwwwwww", "wwwwwwwwwww"];
        let hem = |a: &str, b: &str| {
            let mut v: Vec<&str> = ghost_body.to_vec();
            v.push(a);
            v.push(b);
            Sprite::new(&v)
        };
        let tomb_art = ["..sss..", ".sssss.", "sssdsss", "ssdddss", "sssdsss", "sssdsss", "sssssss", "sssssss"];
        Halloween {
            fog_ph: [r.f() * 6.28, r.f() * 6.28, r.f() * 6.28, r.f() * 6.28],
            wisps: (0..6).map(|_| [r.f(), 0.2 + 0.75 * r.f(), r.f() * 6.28, 0.02 + 0.03 * r.f()]).collect(),
            bats: (0..3).map(|_| Bat { x: None, y: 0.0, v: 0.0, amp: 0.0, ph: 0.0, first: true }).collect(),
            spider_t: 0,
            ghost: None,
            gy: 0.0,
            wait: 80,
            scare: -1,
            night: None,
            pumpkin_ph: [r.f() * 6.28, r.f() * 6.28],
            web: Sprite::new(&["w..w...w..w", ".w.w..w..w.", "..wwwwwww..", "ww.w.w..w..", "..w..ww.w..", ".w..w..ww..",
                               "w..w...w.w.", "..w...w..w.", ".w...w....w", "w...w......"]),
            spider: Sprite::new(&["w..kk..w", ".wkkkkw.", "wkrkkrkw", ".wkkkkw.", "w.w..w.w"]),
            bat_up: Sprite::new(&["b.........b", "bb..b.b..bb", ".bbbrbrbbb.", "....bbb...."]),
            bat_down: Sprite::new(&["....b.b....", "..bbrbrbb..", ".bbbbbbbbb.", "bb.......bb"]),
            ghost_hem: [hem("ww.www.www.", "w...w...w.."), hem(".www.www.ww", "..w...w...w")],
            moon: Sprite::new(&["...mmmmm...", "..mmmmmmm..", ".mmmmmmcmm.", "mmccmmmmmmm", "mmccmmmmmmm", "mmmmmmmmccm",
                                "mmmmmmmmccm", ".mmmcmmmmm.", "..mmmmmmm..", "...mmmmm..."]),
            tree: Sprite::new(&[".t.....t....", "..t...t..t..", "t..t.t..t...", ".t..tt.t....", "..t.tttt....", "...ttt......",
                                "....tt......", "....tt......", "....tt......", "...tttt....."]),
            tombs: vec![
                (Sprite::new(&tomb_art), 0.31, 8.0),
                (Sprite::new(&["..c..", "ccccc", "..c..", "..c..", "..c..", "..c.."]), 0.38, 6.0),
                (Sprite::new(&[".sssss.", "sssssss", "sdsdsds", "sssssss", "sssssss"]), 0.66, 5.0),
            ],
            pumpkin: Sprite::new(&["....g....", ".ooogooo.", "oyyoooyyo", "ooyoooyoo", "ooooooooo", "oyoyyyoyo", ".oyyyyyo."]),
            ground: Sprite::new(&ground),
            face: Sprite::new(&[
                "rrr................rrr", "rrrrr............rrrrr", "rryyrr..........rryyrr", "rryyrr..........rryyrr",
                "rryyrr..........rryyrr", ".rrrr............rrrr.", "......................", "......................",
                "m....................m", "mm..................mm", ".mmwmmwmmwmmwmmwmmwmm.", "..mmmmmmmmmmmmmmmmmm..",
                "....mmwmmwmmwmmwmm....", ".......mmmmmmmm.......",
            ]),
        }
    }

    fn step(&mut self, t: i64, r: &mut Rng, sw: f32, sh: f32, w: f32, h: f32, f: &mut SceneFrame) {
        let tf = t as f32;
        // Fog creeping along the bottom
        for (i, (hex, op)) in [("#86EFAC", 0.10), ("#A78BFA", 0.12), ("#86EFAC", 0.08), ("#C4B5FD", 0.10)].iter().enumerate() {
            let ph = self.fog_ph[i];
            let fw = w * (0.7 + 0.15 * i as f32);
            let fh = 70.0 + 15.0 * i as f32;
            let k = 0.7 + 0.3 * (tf / 40.0 + ph).sin();
            let cx = w * (0.5 + 0.45 * (tf / (260.0 + 40.0 * i as f32) + ph).sin());
            glow(&mut f.back, cx, h - fh * 0.55 + fh / 2.0, fw / 2.0, fh / 2.0, hex, op * k);
        }
        // Will-o'-the-wisps
        for o in &mut self.wisps {
            let a = (tf * o[3] + o[2]).sin().max(0.0);
            if a <= 0.01 {
                o[0] = r.f();
                o[1] = 0.2 + 0.75 * r.f();
            }
            let x = o[0] * w + 6.0 * (tf / 23.0 + o[2]).sin();
            let y = o[1] * h + 4.0 * (tf / 31.0 + o[2]).cos();
            glow(&mut f.back, x, y, 6.0, 6.0, "#4ADE80", 0.5 * a);
            f.back.push(Op::Rect(x - 1.0, y - 1.0, 2.0, 2.0, fade(hx("#FFBBF7D0"), a)));
        }
        // The spider in its web
        let wc = cols(&[('w', "#59E9D5FF")]);
        self.web.draw(&mut f.back, w - 22.0, 0.0, 2.0, &wc, 1.0);
        self.spider_t += 1;
        let cycle = self.spider_t % 400;
        let down = if cycle < 150 { 0.0 } else if cycle < 230 { (cycle - 150) as f32 / 80.0 } else if cycle < 300 { 1.0 } else { 1.0 - (cycle - 300) as f32 / 100.0 };
        let sy = 10.0 + 50.0 * down + if (230..300).contains(&cycle) { 2.0 * (tf / 6.0).sin() } else { 0.0 };
        f.back.push(Op::Rect(w - 8.0, 0.0, 1.0, sy, hx("#59E9D5FF")));
        self.spider.draw(&mut f.back, w - 14.0, sy, 1.5, &cols(&[('k', "#FF1C1326"), ('w', "#FF9F86C0"), ('r', "#FFF87171")]), 1.0);
        // Bats
        let bc = cols(&[('b', "#FF7353A0"), ('r', "#FFF87171")]);
        for b in &mut self.bats {
            if b.x.is_none() {
                b.x = Some(if b.first { w * r.f() } else { -20.0 - w * 2.0 * r.f() });
                b.first = false;
                b.y = h * (0.05 + 0.5 * r.f());
                b.v = 0.9 + 0.8 * r.f();
                b.amp = 4.0 + 10.0 * r.f();
                b.ph = r.f() * 6.28;
            }
            let x = b.x.unwrap() + b.v;
            if x > w + 20.0 {
                b.x = None;
                continue;
            }
            b.x = Some(x);
            let flap = ((tf / 2.0 + b.ph).floor() as i64) % 2 == 0;
            let sp = if flap { &self.bat_up } else { &self.bat_down };
            sp.draw(&mut f.back, x.round(), (b.y + b.amp * (tf / 9.0 + b.ph).sin()).round(), SPOOK_PX, &bc, 1.0);
        }
        // The ghost
        match self.ghost {
            None => {
                self.wait -= 1;
                if self.wait <= 0 {
                    self.ghost = Some(0.0);
                    self.gy = h * (0.25 + 0.4 * r.f());
                }
            }
            Some(g) => {
                let g = g + 0.004;
                if g >= 1.0 {
                    self.ghost = None;
                    self.wait = 300 + r.n(500) as i32;
                } else {
                    self.ghost = Some(g);
                    let a = 0.45 * (std::f32::consts::PI * g).sin();
                    let hem = &self.ghost_hem[((tf / 5.0).floor() as i64 % 2) as usize];
                    hem.draw(&mut f.back, (w - (w + 22.0) * g).round(), (self.gy + 6.0 * (tf / 12.0).sin()).round(), 2.0,
                        &cols(&[('w', "#FFF5F3FF"), ('k', "#FF1C1326")]), a);
                }
            }
        }
        // Midnight strikes - one night in three, while the card is on screen
        if self.scare < 0 && t % 10 == 0 {
            let now = Local::now();
            if now.hour() == 0 && now.minute() == 0 && self.night != Some(now.date_naive()) {
                self.night = Some(now.date_naive());
                if r.n(3) == 0 {
                    self.scare = 0;
                }
            }
        }
        if self.scare >= 0 {
            self.step_scare(self.scare, w, h, f);
            self.scare += 1;
            if self.scare >= SCARE_LEN {
                self.scare = -1;
            }
        }

        // The sky row: a big moon over a graveyard
        let floor = sh - 3.0 * SPOOK_PX;
        let mx = (sw * 0.46).round();
        glow(&mut f.sky, mx + 5.5 * SPOOK_PX, 3.0 + 5.5 * SPOOK_PX, 22.0, 22.0, "#FDBA74", 0.45 * (0.8 + 0.2 * (tf / 30.0).sin()));
        self.moon.draw(&mut f.sky, mx, 3.0, SPOOK_PX, &cols(&[('m', "#FFFDE68A"), ('c', "#FFF5C66B")]), 1.0);
        self.tree.draw(&mut f.sky, (sw * 0.13).round(), floor + SPOOK_PX - 10.0 * SPOOK_PX, SPOOK_PX, &cols(&[('t', "#FF5B4A66")]), 1.0);
        let tc = cols(&[('s', "#FF6B6478"), ('d', "#FF453E52"), ('c', "#FF6B6478")]);
        for (sp, fx, ht) in &self.tombs {
            sp.draw(&mut f.sky, (sw * fx).round(), floor + SPOOK_PX - ht * SPOOK_PX, SPOOK_PX, &tc, 1.0);
        }
        for (i, fx) in [0.24f32, 0.58].iter().enumerate() {
            let ph = self.pumpkin_ph[i];
            let fl = 0.65 + 0.2 * (tf / 2.3 + ph).sin() + 0.15 * (tf / 1.3 + ph * 2.0).sin();
            let (x, y) = ((sw * fx).round(), floor + SPOOK_PX - 7.0 * SPOOK_PX);
            glow(&mut f.sky, x + 4.5 * SPOOK_PX, y + 3.5 * SPOOK_PX, 13.0, 13.0, "#FB923C", 0.5 * fl);
            self.pumpkin.draw(&mut f.sky, x, y, SPOOK_PX, &cols(&[('o', "#FFEA580C"), ('g', "#FF4D7C0F")]), 1.0);
            self.pumpkin.draw(&mut f.sky, x, y, SPOOK_PX, &cols(&[('y', "#FF7C2D12")]), 1.0);
            self.pumpkin.draw(&mut f.sky, x, y, SPOOK_PX, &cols(&[('y', "#FFFDE047")]), fl);
        }
        self.ground.draw(&mut f.sky, 0.0, floor, SPOOK_PX, &cols(&[('d', "#FF2E1F3D"), ('g', "#FF3F2F52")]), 1.0);
    }

    /// The scare: lightning twice, the lights go out, a huge face looms, blinks and fades.
    fn step_scare(&self, k: i32, w: f32, h: f32, f: &mut SceneFrame) {
        let flash = match k { 0 => 0.5, 1 => 0.15, 3 => 0.4, 4 => 0.1, _ => 0.0 };
        let dark = if k < 4 { 0.0 } else if k < 12 { (k - 4) as f32 / 8.0 } else if k < SCARE_LEN - 12 { 1.0 } else { (SCARE_LEN - k) as f32 / 12.0 };
        f.top.push(Op::Rect(0.0, 0.0, w, h, fade(hx("#FF07040B"), 0.8 * dark)));
        f.top.push(Op::Rect(0.0, 0.0, w, h, fade(hx("#FFF5F3FF"), flash)));
        let face_a = if k < 12 { 0.0 } else if k < 30 { (k - 12) as f32 / 18.0 } else if k < SCARE_LEN - 16 { 1.0 } else { ((SCARE_LEN - 6 - k) as f32 / 10.0).max(0.0) };
        if face_a > 0.0 {
            // Creeping a little closer while it is there
            let z = 0.9 + 0.15 * k as f32 / SCARE_LEN as f32;
            let px = 6.0 * z;
            let (fw, fh) = (22.0 * px, 14.0 * px);
            let (x, y) = (((w - fw) / 2.0).round(), ((h - 84.0) * 0.4 + (84.0 - fh) / 2.0).round());
            for ex in [3.0f32, 19.0] {
                glow(&mut f.top, x + ex * px, y + 3.0 * px, 35.0 * z, 35.0 * z, "#DC2626", 0.6 * face_a);
            }
            self.face.draw(&mut f.top, x, y, px, &cols(&[('m', "#FFEA580C"), ('w', "#FF07040B")]), face_a);
            if !(40..43).contains(&k) {
                self.face.draw(&mut f.top, x, y, px, &cols(&[('r', "#FFDC2626"), ('y', "#FFFEF08A")]), face_a);
            }
        }
        if k == SCARE_LEN - 10 {
            f.mascot_act = Some("jump"); // Clawd startles as the lights come back
        }
    }
}

// ----------------------------------------------------------------- christmas ----

const XMAS_PX: f32 = 1.6;

struct Flake {
    x: f32,
    y: f32,
    v: f32,
    ph: f32,
    amp: f32,
    size: f32,
    cross: bool,
}

struct Christmas {
    flakes: Vec<Flake>,
    sleigh: Option<f32>,
    wait: i32,
    drift: Sprite,
    house: Sprite,
    snowman: Sprite,
    tree: Sprite,
    sleigh_frames: [Sprite; 2],
    flake_cross: Sprite,
}

fn sleigh_art(f: i32) -> Vec<String> {
    let legs = if f == 0 { ".e...e..." } else { "e.....e.." };
    let sleigh = ["....w......", "...rr......", "..rffr.....", "..wwwwkk...", "y.rrrrkkk..", "yqqqqqqqqq.", ".yyyyyyyyyy"];
    let deer = [".........", "......a.a", ".......a.", "......ddn", ".ddddddd.", ".dddddd..", legs];
    let reins = ["..", "..", "..", "..", "ll", "..", ".."];
    (0..7).map(|r| format!("{}{}{}{}{}", sleigh[r], reins[r], deer[r].replace('n', "d"), reins[r], deer[r])).collect()
}

impl Christmas {
    fn new(r: &mut Rng) -> Self {
        let mut drift = vec![String::new(); 5];
        for x in 0..170 {
            let top = (1.6 + 1.2 * (x as f32 / 9.0).sin() + 0.8 * (x as f32 / 4.0 + 1.0).sin()).round() as i32;
            for (row, line) in drift.iter_mut().enumerate() {
                let row = row as i32;
                line.push(if row < top { '.' } else if row == top && row < 4 { 'b' } else { 'w' });
            }
        }
        let sizes = [1.0f32, 1.5, 1.5, 2.0];
        Christmas {
            flakes: (0..44).map(|i| Flake { x: 0.0, y: -99.0, v: 0.0, ph: 0.0, amp: 0.0, size: sizes[r.n(4) as usize], cross: i % 8 == 0 }).collect(),
            sleigh: None,
            wait: 120,
            drift: Sprite::new(&drift),
            house: Sprite::new(&["......w.cc...", ".....wwwcc...", "....wwwwwc...", "...wwwwwww...", "..wwwwwwwww..", ".wwwwwwwwwww.",
                                 "..rrrrrrrrr..", "..hhhhhhhhh..", "..hyyhhhddh..", "..hyyhhhddh..", "..hhhhhhddh.."]),
            snowman: Sprite::new(&["....kkk....", "....kkk....", "...kkkkk...", "...wwwww...", "...wewew...", "...wwwnn...", "...wwwww...",
                                   "..rrrrrrr..", "a..wwwwr..a", ".awwwbwwra.", "..wwwwwwww.", ".wwwwbwwww.", ".wwwwwwwww.", "..wwwwwww.."]),
            tree: Sprite::new(&["......s......", ".....sss.....", "......g......", ".....ggg.....", "....gggrg....", "...ggwggwg...",
                                ".....gyg.....", "....ggggb....", "...grggggg...", "..gwgggywgg..", "....bgggg....", "...ggggrgg...",
                                "..gyggggggb..", ".wggrgggyggw.", "gggggbggggrgg", ".....ttt.....", ".....ttt....."]),
            sleigh_frames: [Sprite::new(&sleigh_art(0)), Sprite::new(&sleigh_art(1))],
            flake_cross: Sprite::new(&[".w.", "www", ".w."]),
        }
    }

    fn sag(x: f32) -> f32 {
        2.0 + 5.0 * (std::f32::consts::PI * ((x % 56.0) / 56.0)).sin()
    }

    fn step(&mut self, t: i64, r: &mut Rng, sw: f32, sh: f32, w: f32, h: f32, f: &mut SceneFrame) {
        let tf = t as f32;
        // Snow over the whole card
        for fl in &mut self.flakes {
            if fl.y > h + 4.0 || fl.y < -50.0 {
                fl.x = r.f() * w;
                fl.y = if fl.y < -50.0 { r.f() * h } else { -4.0 };
                fl.v = 0.25 + 0.5 * r.f();
                fl.amp = 1.0 + 3.0 * r.f();
                fl.ph = r.f() * 6.28;
            }
            fl.y += fl.v;
            let x = fl.x + fl.amp * (tf / 15.0 + fl.ph).sin();
            if fl.cross {
                self.flake_cross.draw(&mut f.back, x, fl.y, 1.2, &cols(&[('w', "#CCF8FAFC")]), 1.0);
            } else {
                f.back.push(Op::Rect(x, fl.y, fl.size, fl.size, hx("#B3F8FAFC")));
            }
        }
        // The garland: a sagging wire and bulbs lit one colour after another
        let mut x = 0.0f32;
        while x < w {
            f.back.push(Op::Line(x, Self::sag(x), x + 2.0, Self::sag(x + 2.0), 1.0, hx("#80584A4E")));
            x += 2.0;
        }
        let bulb_cols = ["#F87171", "#FCD34D", "#4ADE80", "#60A5FA"];
        let lit = ((tf / 8.0).floor() as i64 % 4) as usize;
        for i in 0..36 {
            let bx = 7.0 + i as f32 * 14.0;
            if bx >= w - 4.0 {
                break;
            }
            let on = i % 4 == lit;
            let y = Self::sag(bx);
            glow(&mut f.back, bx, y + 2.0, 5.0, 5.0, bulb_cols[i % 4], 0.45 * if on { 0.9 } else { 0.25 });
            f.back.push(Op::Rect(bx - 1.0, y + 0.5, 2.0, 3.0, fade(hx(bulb_cols[i % 4]), if on { 1.0 } else { 0.55 })));
        }

        // The sky row: a house, a snowman, a tree, snowdrifts and now and then Santa
        let floor = sh - 3.0 * XMAS_PX;
        let (hxp, hyp) = ((sw * 0.24).round(), floor - 11.0 * XMAS_PX);
        self.house.draw(&mut f.sky, hxp, hyp, XMAS_PX,
            &cols(&[('c', "#FF7F1D1D"), ('w', "#FFF1F5F9"), ('r', "#FF991B1B"), ('h', "#FF92400E"), ('d', "#FF451A03")]), 1.0);
        let fl = 0.75 + 0.15 * (tf / 3.0).sin() + 0.1 * (tf / 1.7).sin();
        self.house.draw(&mut f.sky, hxp, hyp, XMAS_PX, &cols(&[('y', "#FFFDE68A")]), fl);
        glow(&mut f.sky, hxp + 3.5 * XMAS_PX, hyp + 9.0 * XMAS_PX, 7.0, 7.0, "#FCD34D", 0.5 * fl);
        for i in 0..4 {
            let k = (tf / 60.0 + i as f32 / 4.0) % 1.0;
            let s = XMAS_PX * (1.0 + k);
            f.sky.push(Op::Rect(hxp + 8.5 * XMAS_PX + 2.0 * k + (tf / 9.0 + i as f32 / 4.0 * 6.0).sin() * k * 2.0, hyp - k * 14.0, s, s,
                fade(hx("#FFCBD5E1"), 0.7 * (1.0 - k))));
        }
        self.snowman.draw(&mut f.sky, (sw * 0.41).round(), floor - 13.0 * XMAS_PX, XMAS_PX,
            &cols(&[('k', "#FF1F2937"), ('w', "#FFF8FAFC"), ('e', "#FF0F172A"), ('n', "#FFFB923C"), ('r', "#FFDC2626"), ('b', "#FF334155"), ('a', "#FF92400E")]), 1.0);
        let (tx, ty) = ((sw * 0.56).round(), floor - 16.0 * XMAS_PX);
        glow(&mut f.sky, tx + 6.5 * XMAS_PX, ty + XMAS_PX, 8.0, 8.0, "#FDE047", 0.55 * (0.6 + 0.4 * (tf / 7.0).sin()));
        self.tree.draw(&mut f.sky, tx, ty, XMAS_PX, &cols(&[('g', "#FF15803D"), ('w', "#FFE2E8F0"), ('t', "#FF78350F"), ('s', "#FFFDE047")]), 1.0);
        self.tree.draw(&mut f.sky, tx, ty, XMAS_PX, &cols(&[('r', "#FF14532D"), ('y', "#FF14532D"), ('b', "#FF14532D")]), 1.0);
        for (i, (k, c)) in [('r', "#FFF87171"), ('y', "#FFFCD34D"), ('b', "#FF60A5FA")].iter().enumerate() {
            let a = (0.5 + 0.7 * (tf / 5.0 + i as f32 * 2.1).sin()).clamp(0.0, 1.0);
            self.tree.draw(&mut f.sky, tx, ty, XMAS_PX, &cols(&[(*k, c)]), a);
        }
        self.drift.draw(&mut f.sky, 0.0, floor - 2.0 * XMAS_PX, XMAS_PX, &cols(&[('w', "#F2F1F5F9"), ('b', "#FFFFFFFF")]), 1.0);
        let sleigh_w = 33.0 * XMAS_PX;
        match self.sleigh {
            None => {
                self.wait -= 1;
                if self.wait <= 0 {
                    self.sleigh = Some(-sleigh_w);
                }
            }
            Some(sx) => {
                let sx = sx + 0.7;
                if sx > sw {
                    self.sleigh = None;
                    self.wait = 400 + r.n(600) as i32;
                } else {
                    self.sleigh = Some(sx);
                    let fr = &self.sleigh_frames[((tf / 3.0).floor() as i64 % 2) as usize];
                    fr.draw(&mut f.sky, sx.round(), (4.0 + 2.0 * (tf / 10.0).sin()).round(), XMAS_PX,
                        &cols(&[('r', "#FFEF4444"), ('w', "#FFF8FAFC"), ('f', "#FFFED7AA"), ('y', "#FFFBBF24"), ('q', "#FFB91C1C"),
                                ('k', "#FF78350F"), ('l', "#FFFCD34D"), ('a', "#FFD6A35C"), ('d', "#FFB45309"), ('e', "#FF78350F"), ('n', "#FFF87171")]), 1.0);
                }
            }
        }
    }
}

// ----------------------------------------------------------------- cyberpunk ----

const CYBER_PX: f32 = 1.6;
const CITY_ROWS: usize = 26;
const CITY_COLS: usize = 170;
const TOWER_X: usize = 92;
const RELIC_LEN: i32 = 110;
const BEAM_LEN: f32 = 80.0;

#[derive(Clone)]
struct Block {
    x: usize,
    w: usize,
    h: usize,
    nowin: bool,
}

struct Car {
    sprite: Sprite,
    px: f32,
    dir: f32,
    v: f32,
    w: f32,
    x: Option<f32>,
    fy: f32,
    ph: f32,
    far: bool,
}

struct Sign {
    sprite: Sprite,
    hex: &'static str,
    gw: f32,
    gh: f32,
    block: Block,
    dx: f32,
    dy: f32,
    off: i32,
}

struct Cyberpunk {
    glow_ph: [f32; 3],
    rain: Vec<[f32; 4]>, // x, y, v, len
    glitch: i32,
    wait: i32,
    jx: f32,
    bars: Vec<Option<(f32, f32, f32, f32)>>,
    relic: i32,
    relic_night: Option<NaiveDate>,
    far: Sprite,
    far_ph: [f32; 3],
    near: Sprite,
    near_ph: [f32; 2],
    cars: Vec<Car>,
    signs: Vec<Sign>,
}

fn city_art(blocks: &[Block], lit: u32, wins: &[u8], r: &mut Rng) -> Vec<String> {
    let mut g = vec![vec![b'.'; CITY_COLS]; CITY_ROWS];
    for b in blocks {
        for (y, row) in g.iter_mut().enumerate().skip(CITY_ROWS - b.h.min(CITY_ROWS)) {
            for x in b.x..(b.x + b.w).min(CITY_COLS) {
                row[x] = b'b';
                // Windows: every other cell inside the walls, some of them lit
                let (wx, wy) = (x - b.x, y - (CITY_ROWS - b.h));
                if b.nowin || wx < 1 || wx >= b.w - 1 || wy < 1 || wx % 2 == 0 || wy % 2 == 0 {
                    continue;
                }
                if r.n(100) < lit {
                    row[x] = wins[r.n(wins.len() as u32) as usize];
                }
            }
        }
    }
    g.into_iter().map(|v| String::from_utf8(v).unwrap()).collect()
}

impl Cyberpunk {
    fn new(r: &mut Rng) -> Self {
        let mut far = Vec::new();
        let mut x = 0;
        while x < CITY_COLS {
            let w = 5 + r.n(8) as usize;
            far.push(Block { x, w, h: 8 + r.n(10) as usize, nowin: false });
            x += w + r.n(2) as usize;
        }
        far.push(Block { x: TOWER_X, w: 9, h: 21, nowin: false });
        far.push(Block { x: TOWER_X + 2, w: 5, h: 24, nowin: true });
        far.push(Block { x: TOWER_X + 4, w: 1, h: 26, nowin: true });
        let far_art = city_art(&far, 22, b"xyz", r);
        let mut near = Vec::new();
        x = 0;
        while x < CITY_COLS {
            let w = 6 + r.n(9) as usize;
            near.push(Block { x, w, h: 3 + r.n(7) as usize, nowin: false });
            x += w + r.n(3) as usize;
        }
        // Signs go on two near blocks: the tallest starting in each range
        let pick = |near: &[Block], from: f32, to: f32| -> usize {
            let mut best: Option<usize> = None;
            for (i, b) in near.iter().enumerate() {
                if b.x as f32 >= CITY_COLS as f32 * from && b.x as f32 <= CITY_COLS as f32 * to && best.map(|j| b.h > near[j].h).unwrap_or(true) {
                    best = Some(i);
                }
            }
            best.unwrap_or(0)
        };
        let roof = pick(&near, 0.45, 0.55);
        let side = pick(&near, 0.26, 0.36);
        near[roof].h = near[roof].h.max(6);
        near[roof].w = near[roof].w.max(13);
        near[side].h = near[side].h.max(12);
        let near_art = city_art(&near, 30, b"uv", r);
        let roof_b = near[roof].clone();
        let side_b = near[side].clone();
        Cyberpunk {
            glow_ph: [r.f() * 6.28, r.f() * 6.28, r.f() * 6.28],
            rain: (0..36).map(|_| [0.0, -999.0, 0.0, 6.0 + r.n(7) as f32]).collect(),
            glitch: -1,
            wait: 150,
            jx: 0.0,
            bars: vec![None; 5],
            relic: -1,
            relic_night: None,
            far: Sprite::new(&far_art),
            far_ph: [r.f() * 6.28, r.f() * 6.28, r.f() * 6.28],
            near: Sprite::new(&near_art),
            near_ph: [r.f() * 6.28, r.f() * 6.28],
            cars: vec![
                Car { sprite: Sprite::new(&["...kkkk...", "rkkkkkkkkh", "..k....k.."]), px: CYBER_PX, dir: 1.0, v: 0.9, w: 10.0 * CYBER_PX, x: None, fy: 0.0, ph: 0.0, far: false },
                Car { sprite: Sprite::new(&[".kkk.", "hkkkr"]), px: 1.2, dir: -1.0, v: 0.5, w: 5.0 * 1.2, x: None, fy: 0.0, ph: 0.0, far: true },
            ],
            signs: vec![
                Sign { sprite: Sprite::new(&["nnn.nnn.nnn.nnn", "..n.n.n...n...n", "nnn.n.n...n...n", "n...n.n...n...n", "nnn.nnn...n...n"]),
                       hex: "#FF00F0FF", gw: 14.0, gh: 10.0, dx: ((roof_b.w as f32 - 15.0) / 2.0).floor(), dy: -6.0, block: roof_b, off: 0 },
                Sign { sprite: Sprite::new(&["nnn", "n.n", "nnn", "...", ".n.", "nnn", ".n.", "...", "n.n", ".n.", "n.n"]),
                       hex: "#FFFF2A6D", gw: 10.0, gh: 14.0, dx: side_b.w as f32, dy: 1.0, block: side_b, off: 0 },
            ],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, t: i64, r: &mut Rng, sw: f32, sh: f32, w: f32, h: f32, sky_y: f32, asleep: bool, lang: &str, f: &mut SceneFrame) {
        let tf = t as f32;
        // The city's glow along the bottom
        for (i, (hex, op)) in [("#FF2A6D", 0.13), ("#05D9E8", 0.10), ("#B026FF", 0.10)].iter().enumerate() {
            let ph = self.glow_ph[i];
            let gw = w * (0.8 + 0.2 * i as f32);
            let gh = 90.0 + 20.0 * i as f32;
            let k = 0.75 + 0.25 * (tf / 35.0 + ph).sin();
            let cx = w * (0.5 + 0.4 * (tf / (300.0 + 50.0 * i as f32) + ph).sin());
            glow(&mut f.back, cx, h, gw / 2.0, gh / 2.0, hex, op * k);
        }
        // Neon rain
        let rain_cols = ["#8005D9E8", "#6605D9E8", "#66FF2A6D", "#4DE0F2FE"];
        for (i, d) in self.rain.iter_mut().enumerate() {
            if d[1] > h {
                d[0] = (r.f() * w).round();
                d[1] = if d[1] < -100.0 { r.f() * h } else { -12.0 - 40.0 * r.f() };
                d[2] = 5.0 + 4.0 * r.f();
            } else if d[1] < -100.0 {
                d[0] = (r.f() * w).round();
                d[1] = r.f() * h;
                d[2] = 5.0 + 4.0 * r.f();
            }
            d[1] += d[2];
            f.back.push(Op::Rect(d[0], d[1].round(), 1.0, d[3], hx(rain_cols[i % 4])));
        }
        // A glitch: bars torn across, the sky row jerking aside
        if self.glitch < 0 {
            self.wait -= 1;
            if self.wait <= 0 {
                self.glitch = 0;
            }
        }
        if self.glitch >= 0 {
            for b in self.bars.iter_mut() {
                *b = if r.n(3) == 0 { None } else {
                    let bw = w * (0.2 + 0.7 * r.f());
                    Some((r.f() * (w - bw), r.f() * h, bw, 1.0 + r.n(4) as f32))
                };
            }
            self.jx = if r.n(2) == 0 { -2.0 } else { 2.0 };
            self.glitch += 1;
            if self.glitch >= 7 {
                self.glitch = -1;
                self.wait = 250 + r.n(450) as i32;
                self.jx = 0.0;
                self.bars.iter_mut().for_each(|b| *b = None);
            }
        }
        for (b, hex) in self.bars.iter().zip(["#66FF003C", "#5500F0FF", "#4DFF003C", "#4400F0FF", "#33FCEE0A"]) {
            if let Some((x, y, bw, bh)) = b {
                f.back.push(Op::Rect(*x, *y, *bw, *bh, hx(hex)));
            }
        }
        // 20:77 (21:17, that is) strikes - while Clawd sleeps, once an evening
        if self.relic < 0 && t % 10 == 0 {
            let now = Local::now();
            if now.hour() == 21 && now.minute() == 17 && self.relic_night != Some(now.date_naive()) && asleep {
                self.relic_night = Some(now.date_naive());
                self.relic = 0;
            }
        }
        if self.relic >= 0 {
            self.step_relic(self.relic, r, w, h, sky_y + sh + 8.0, lang, f);
            self.relic += 1;
            if self.relic >= RELIC_LEN {
                self.relic = -1;
                self.jx = 0.0;
            }
        }

        // The sky row: the skyline, the tower's beacon and searchlights, cars and signs
        let jx = self.jx;
        let top = (sh - CITY_ROWS as f32 * CYBER_PX).round();
        let tower_x = jx + (TOWER_X + 4) as f32 * CYBER_PX;
        // Searchlights sweep the sky above the row: on the backdrop, from the tower's top
        for ph in [0.0f32, 2.6] {
            let a = (38.0 * (tf / 55.0 + ph).sin()).to_radians();
            let (bx, by) = (crate::card_ui::CARD_PAD_X + tower_x + CYBER_PX / 2.0, sky_y + top);
            let rot = |dx: f32, dy: f32| (bx + dx * a.cos() - dy * a.sin(), by + dx * a.sin() + dy * a.cos());
            // A cone widening upwards, brighter towards its open end: four bands
            for k in 0..4 {
                let (y0, y1) = (-BEAM_LEN * k as f32 / 4.0, -BEAM_LEN * (k + 1) as f32 / 4.0);
                let (h0, h1) = (8.0 * k as f32 / 4.0, 8.0 * (k + 1) as f32 / 4.0);
                f.back.push(Op::Poly(vec![rot(-h0, y0), rot(h0, y0), rot(h1, y1), rot(-h1, y1)],
                    Color::argb((0x33 as f32 * (k as f32 + 0.5) / 4.0) as u8, 0x05, 0xD9, 0xE8)));
            }
        }
        self.far.draw(&mut f.sky, jx, top, CYBER_PX, &cols(&[('b', "#FF1E1436")]), 1.0);
        for (i, (k, c)) in [('x', "#B3FCEE0A"), ('y', "#9905D9E8"), ('z', "#99FF2A6D")].iter().enumerate() {
            let a = (0.75 + 0.5 * (tf / 70.0 + self.far_ph[i]).sin()).clamp(0.15, 1.0);
            self.far.draw(&mut f.sky, jx, top, CYBER_PX, &cols(&[(*k, c)]), a);
        }
        if (t % 14) < 4 {
            glow(&mut f.sky, tower_x + CYBER_PX / 2.0, top + CYBER_PX / 2.0, 6.0, 6.0, "#FF003C", 0.6);
            f.sky.push(Op::Rect(tower_x, top, CYBER_PX, CYBER_PX, hx("#FFFF003C")));
        }
        for c in self.cars.iter_mut() {
            if c.x.is_none() {
                c.x = Some(if c.dir < 0.0 { sw + sw * r.f() } else { -c.w - sw * r.f() });
                c.fy = 0.15 + 0.35 * r.f();
                c.ph = r.f() * 6.28;
            }
            let x = c.x.unwrap() + c.dir * c.v;
            if (c.dir < 0.0 && x < -c.w) || (c.dir > 0.0 && x > sw) {
                c.x = None;
                continue;
            }
            c.x = Some(x);
            let (cx, cy) = (x.round(), (c.fy * sh + 1.2 * (tf / 13.0 + c.ph).sin()).round());
            let a = if c.far { 0.75 } else { 1.0 };
            let lamp = if c.dir > 0.0 { c.w } else { 0.0 };
            glow(&mut f.sky, cx + lamp, cy + c.px * 1.5, 5.0, 5.0, "#E0FFFF", 0.45 * a);
            c.sprite.draw(&mut f.sky, cx, cy, c.px, &cols(&[('k', "#FF3B3656"), ('h', "#FFE0FFFF"), ('r', "#FFFF003C")]), a);
        }
        self.near.draw(&mut f.sky, jx, top, CYBER_PX, &cols(&[('b', "#FF0B0716")]), 1.0);
        for (i, (k, c)) in [('u', "#FFFCEE0A"), ('v', "#E605D9E8")].iter().enumerate() {
            let a = (0.75 + 0.5 * (tf / 70.0 + self.near_ph[i]).sin()).clamp(0.15, 1.0);
            self.near.draw(&mut f.sky, jx, top, CYBER_PX, &cols(&[(*k, c)]), a);
        }
        for s in self.signs.iter_mut() {
            // Now and then a sign stutters: a few ticks blinking off and on
            if s.off == 0 && r.n(160) == 0 {
                s.off = 8;
            }
            let mut vis = true;
            if s.off > 0 {
                vis = [false, true, false, false, true, false, true, true][(8 - s.off) as usize];
                s.off -= 1;
            }
            let a = if vis { 0.85 + 0.15 * (tf / 3.0).sin() } else { 0.12 };
            let x = jx + (s.block.x as f32 + s.dx) * CYBER_PX;
            let y = top + (CITY_ROWS as f32 - s.block.h as f32 + s.dy) * CYBER_PX;
            let (sw_, sh_) = (s.sprite.w as f32 * CYBER_PX, s.sprite.h as f32 * CYBER_PX);
            glow(&mut f.sky, x + sw_ / 2.0, y + sh_ / 2.0, (sw_ + s.gw) / 2.0, (sh_ + s.gh) / 2.0, &format!("#{}", &s.hex[3..]), 0.55 * a);
            s.sprite.draw(&mut f.sky, x, y, CYBER_PX, &[(b'n', hx(s.hex))], a);
        }
    }

    /// The malfunction: a storm of glitches, the card flushes red, an error box types out
    /// a quote, and Clawd, woken up, waves.
    #[allow(clippy::too_many_arguments)]
    fn step_relic(&mut self, k: i32, r: &mut Rng, w: f32, h: f32, box_y: f32, lang: &str, f: &mut SceneFrame) {
        let storm = k < 15 || k >= RELIC_LEN - 12;
        let tint = if storm { (k % 2) as f32 * 0.12 } else { 0.07 + 0.04 * (k as f32 / 2.0).sin() };
        f.top.push(Op::Rect(0.0, 0.0, w, h, fade(hx("#FFFF003C"), tint)));
        for hex in ["#99FF003C", "#8800F0FF", "#77FF003C", "#6600F0FF", "#66F2FBFF", "#55FCEE0A"] {
            if !storm && r.n(5) > 0 {
                continue;
            }
            let bw = w * (0.15 + 0.8 * r.f());
            f.top.push(Op::Rect(r.f() * (w - bw), r.f() * h, bw, 1.0 + r.n(5) as f32, hx(hex)));
        }
        if storm {
            self.jx = if r.n(2) == 0 { -3.0 } else { 3.0 };
        } else if self.glitch < 0 {
            self.jx = 0.0;
        }
        if !(storm || k % 17 == 0) {
            let bw = (w - 32.0).max(80.0);
            let q = crate::i18n::tr(lang, "Wake up, Samurai. We have a city to vibecode.");
            let n = (((k - 18) as f32 * 1.4) as i32).clamp(0, q.chars().count() as i32) as usize;
            let mut shown: String = q.chars().take(n).collect();
            if n < q.chars().count() && k % 4 < 2 {
                shown.push('_');
            }
            f.top.push(Op::Rect(16.0, box_y, bw, 58.0, hx("#EE0C0B16")));
            f.top.push(Op::Rect(16.0, box_y, bw, 1.0, hx("#FFFF003C")));
            f.top.push(Op::Rect(16.0, box_y + 57.0, bw, 1.0, hx("#FFFF003C")));
            f.top.push(Op::Rect(16.0, box_y, 1.0, 58.0, hx("#FFFF003C")));
            f.top.push(Op::Rect(15.0 + bw, box_y, 1.0, 58.0, hx("#FFFF003C")));
            f.top.push(Op::Text(crate::i18n::tr(lang, "RELIC: MALFUNCTION").into(), 24.0, box_y + 5.0, bw - 16.0, 9.0, hx("#FFFF003C"), true));
            // The quote three times: red and cyan copies jittering off the white one
            for (c, dx) in [("#B3FF003C", -1.5f32), ("#B300F0FF", 1.5), ("#FFF2FBFF", 0.0)] {
                let j = if dx != 0.0 && r.n(4) == 0 { dx * (2 + r.n(3)) as f32 } else { dx };
                f.top.push(Op::Text(shown.clone(), 24.0 + j, box_y + 19.0, bw - 16.0, 11.0, hx(c), true));
            }
        }
        if k == 55 {
            f.mascot_act = Some("wave");
        }
        // The card goes haywire, stronger in the storms, calm for the last few ticks
        f.haywire = if k >= RELIC_LEN - 4 { 0.0 } else if storm { 0.6 } else { 0.2 };
        // The Netrunner flickers through, then stays a while
        f.jack = k >= 20 && k < RELIC_LEN - 15 && (k >= 48 || (k / 3) % 2 == 0);
        f.relic_k = k;
    }
}

// --------------------------------------------------------------------- space ----

const PLANET_FRAMES: i64 = 120;

struct Planet {
    fx: f32,
    fy: f32,
    amp: f32,
    r: i32,
    px: f32,
    spin: f32,
    seed: f32,
    ring: bool,
    pal: Vec<Color>,
    frames: HashMap<i64, Vec<(u8, u8, Color)>>,
}

struct Space {
    stars: Vec<(f32, f32, f32, usize)>, // x, y, size, group
    groups: Vec<(f32, f32)>,            // ph, v
    bright: Vec<(f32, f32, usize, f32, f32)>, // x, y, colour, ph, v
    ship: f32,
    shoot: i32,
    sx: f32,
    sy: f32,
    planets: Vec<Planet>,
    ship_art: Sprite,
}

const STAR_COLS: [&str; 6] = ["#FFFFFFFF", "#FFE9D5FF", "#FFC4B5FD", "#FFF9A8D4", "#FFA5B4FC", "#FF93C5FD"];

fn mix(a: Color, b: Color, k: f32) -> Color {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
    Color::argb(0xFF, m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

impl Planet {
    /// A pixel sphere with bands of colour wrapped round it, lit from the upper left.
    fn frame(&mut self, k: i64) -> &Vec<(u8, u8, Color)> {
        let (r, seed) = (self.r, self.seed);
        let pal = self.pal.clone();
        self.frames.entry(k).or_insert_with(|| {
            let n = 2 * r + 1;
            let half = n as f32 / 2.0;
            let rot = 2.0 * std::f32::consts::PI * k as f32 / PLANET_FRAMES as f32;
            let dark = hx("#FF0B0518");
            let mut px = Vec::new();
            for j in 0..n {
                for i in 0..n {
                    let dx = (i as f32 + 0.5 - half) / half;
                    let dy = (j as f32 + 0.5 - half) / half;
                    let rr = dx * dx + dy * dy;
                    if rr > 1.0 {
                        continue;
                    }
                    let z = (1.0 - rr).sqrt();
                    let u = dx.atan2(z) + rot;
                    let noise = (u * 3.0 + (dy * 4.0 + seed).sin() * 1.6).sin() + 0.6 * (dy * 6.0 + u * 2.0 + seed).sin() + 0.3 * (u * 7.0 - dy * 5.0).sin();
                    let idx = (((noise + 1.9) / 3.8 * pal.len() as f32).floor() as i32).clamp(0, pal.len() as i32 - 1) as usize;
                    let light = (0.3 + 0.9 * (-0.55 * dx - 0.45 * dy + 0.7 * z)).clamp(0.12, 1.0);
                    px.push((i as u8, j as u8, mix(dark, pal[idx], light)));
                }
            }
            px
        })
    }
}

impl Space {
    fn new(r: &mut Rng) -> Self {
        let (sw, sh) = (262.0f32, 900.0f32);
        let sizes = [1.0f32, 1.0, 1.0, 1.5, 1.5, 2.0];
        let stars = (0..(sw * sh / 1100.0) as usize).map(|_| ((r.f() * sw).round(), (r.f() * sh).round(), sizes[r.n(6) as usize], r.n(10) as usize)).collect();
        let pal = |l: &[&str]| l.iter().map(|h| hx(h)).collect::<Vec<_>>();
        Space {
            stars,
            groups: (0..10).map(|_| (r.f() * 6.28, 0.05 + 0.15 * r.f())).collect(),
            bright: (0..14).map(|_| ((r.f() * sw).round(), (r.f() * sh).round(), r.n(6) as usize, r.f() * 6.28, 0.05 + 0.15 * r.f())).collect(),
            ship: 0.25,
            shoot: -1,
            sx: 0.0,
            sy: 0.0,
            planets: vec![
                Planet { fx: 0.47, fy: 0.45, amp: 0.06, r: 8, px: 1.6, spin: 0.5, seed: 1.3, ring: false,
                         pal: pal(&["#FF2E1065", "#FF6D28D9", "#FFA855F7", "#FFF472B6", "#FF67E8F9", "#FFC084FC"]), frames: HashMap::new() },
                Planet { fx: 0.7, fy: 0.32, amp: 0.03, r: 5, px: 1.6, spin: 0.7, seed: 4.1, ring: true,
                         pal: pal(&["#FF1E1B4B", "#FF3730A3", "#FF6366F1", "#FFA5B4FC", "#FF818CF8"]), frames: HashMap::new() },
            ],
            ship_art: Sprite::new(&["....##....", "..######..", ".##o##o##.", "##########", ".#..##..#."]),
        }
    }

    fn step(&mut self, t: i64, r: &mut Rng, sw: f32, sh: f32, w: f32, h: f32, f: &mut SceneFrame) {
        let tf = t as f32;
        // Nebulae drifting
        for (i, (hex, op)) in [("#7C3AED", 0.22), ("#DB2777", 0.13), ("#4F46E5", 0.15)].iter().enumerate() {
            let k = tf / 300.0 + i as f32 * 2.1;
            let rad = w * (0.45 + 0.1 * i as f32);
            let cx = w * (0.5 + 0.35 * (k + i as f32).sin());
            let cy = h * (0.3 + 0.25 * i as f32 + 0.05 * (k * 1.3).cos());
            glow(&mut f.back, cx, cy, rad, rad * 0.6, hex, *op);
        }
        // Stars twinkling in groups; the bright ones flare with a cross of light
        let group_a: Vec<f32> = self.groups.iter().map(|(ph, v)| 0.25 + 0.3 * (1.0 + (tf * v + ph).sin())).collect();
        for &(x, y, s, g) in &self.stars {
            if y <= h && x <= w {
                f.back.push(Op::Rect(x, y, s, s, fade(hx(STAR_COLS[g % 6]), group_a[g])));
            }
        }
        for &(x, y, c, ph, v) in &self.bright {
            if y > h + 8.0 || x > w + 8.0 {
                continue;
            }
            let tw = 0.5 + 0.5 * (tf * v + ph).sin();
            let a = 0.55 + 0.45 * tw;
            let col = hx(STAR_COLS[c]);
            glow(&mut f.back, x, y, 7.0, 7.0, STAR_COLS[c], 0.25 * a);
            let len = (4.0 + 8.0 * tw) / 2.0;
            f.back.push(Op::Rect(x - len, y - 0.5, len * 2.0, 1.0, fade(col, 0.6 * a)));
            f.back.push(Op::Rect(x - 0.5, y - len, 1.0, len * 2.0, fade(col, 0.6 * a)));
            f.back.push(Op::Rect(x - 1.0, y - 1.0, 2.0, 2.0, fade(col, a)));
        }
        // A shooting star now and then
        if self.shoot < 0 && r.n(220) == 0 {
            self.shoot = 0;
            self.sx = w * (0.3 + 0.7 * r.f());
            self.sy = h * 0.35 * r.f();
        }
        if self.shoot >= 0 {
            let k = self.shoot as f32 / 14.0;
            let (x, y) = (self.sx - k * 120.0, self.sy + k * 45.0);
            for s in 0..8 {
                let (a0, a1) = (s as f32 / 8.0, (s + 1) as f32 / 8.0);
                f.back.push(Op::Line(x + 26.0 * a0, y - 10.0 * a0, x + 26.0 * a1, y - 10.0 * a1, 1.2,
                    Color::argb(((1.0 - a0) * 0.8 * (1.0 - k) * 255.0) as u8, 0xFF, 0xFF, 0xFF)));
            }
            f.back.push(Op::Rect(x - 1.0, y - 1.0, 2.0, 2.0, fade(hx("#FFFFFFFF"), 1.0 - k)));
            self.shoot = if self.shoot >= 14 { -1 } else { self.shoot + 1 };
        }

        // The sky row: two turning planets (one ringed) and a little ship
        for p in self.planets.iter_mut() {
            let fr = ((tf * p.spin).floor() as i64).rem_euclid(PLANET_FRAMES);
            let d = (2 * p.r + 1) as f32 * p.px;
            let cx = sw * (p.fx + p.amp * (tf / 250.0 + p.seed).sin());
            let cy = sh * p.fy + 2.0 * (tf / 45.0 + p.seed).sin();
            let (x, y) = ((cx - d / 2.0).round(), (cy - d / 2.0).round());
            let glow_hex = format!("#{:02X}{:02X}{:02X}", p.pal[2].r, p.pal[2].g, p.pal[2].b);
            glow(&mut f.sky, cx, cy, d, d, &glow_hex, 0.28);
            let ring_col = p.pal[3];
            if p.ring {
                ring_half(&mut f.sky, cx, cy, d, ring_col, true);
            }
            let pxs = p.px;
            for &(i, j, c) in p.frame(fr) {
                f.sky.push(Op::Rect(x + i as f32 * pxs, y + j as f32 * pxs, pxs, pxs, c));
            }
            if p.ring {
                ring_half(&mut f.sky, cx, cy, d, ring_col, false);
            }
        }
        self.ship += 0.002;
        if self.ship > 1.4 {
            self.ship = 0.25;
        }
        let (shx, shy) = ((self.ship * sw).round(), (3.0 + 2.0 * (tf / 12.0).sin()).round());
        let spx = 1.6;
        let fl = (2 + t % 4) as f32 * spx;
        f.sky.push(Op::Rect(shx - fl, shy + 3.0 * spx, fl, spx, hx("#D9F472B6")));
        f.sky.push(Op::Rect(shx - spx, shy + 3.0 * spx, spx, spx, hx("#FFFDE68A")));
        self.ship_art.draw(&mut f.sky, shx, shy, spx, &cols(&[('#', "#FF94A3B8"), ('o', "#FF67E8F9")]), 1.0);
    }
}

/// Half of a planet's ring: the far half behind the planet, the near half in front.
fn ring_half(ops: &mut Vec<Op>, cx: f32, cy: f32, d: f32, c: Color, back: bool) {
    let (rx, ry) = (d * 0.95, d * 0.22);
    let n = 24;
    let (a, b) = if back { (std::f32::consts::PI, 2.0 * std::f32::consts::PI) } else { (0.0, std::f32::consts::PI) };
    let col = fade(c, if back { 0.45 } else { 0.85 });
    for i in 0..n {
        let t0 = a + (b - a) * i as f32 / n as f32;
        let t1 = a + (b - a) * (i + 1) as f32 / n as f32;
        ops.push(Op::Line(cx + rx * t0.cos(), cy + ry * t0.sin(), cx + rx * t1.cos(), cy + ry * t1.sin(), 1.6, col));
    }
}

// --------------------------------------------------------------------- ocean ----

const OCEAN_PX: f32 = 1.6;

struct Fish {
    sprite: Sprite,
    cols: Vec<(u8, Color)>,
    w: f32,
    dir: f32,
    v: f32,
    x: Option<f32>,
    fy: f32,
    ph: f32,
}

struct Ocean {
    beams: Vec<(f32, f32, f32)>, // fx, width, ph
    bubbles: Vec<[f32; 5]>,      // x, y, v, ph, d
    flowers: Vec<(Sprite, Vec<(u8, Color)>, f32, Option<f32>, f32, f32, f32)>, // sprite, cols, size, x, fy, v, ph
    sand: Sprite,
    star: Sprite,
    kelp: Vec<(Sprite, f32, f32, f32)>, // sprite, fx, height, ph
    fish: Vec<Fish>,
    bell: Sprite,
    legs: [Sprite; 2],
}

fn flower_art(n: usize) -> Vec<String> {
    let half = n as f32 / 2.0;
    (0..n)
        .map(|j| {
            (0..n)
                .map(|i| {
                    let dx = (i as f32 + 0.5 - half) / half;
                    let dy = (j as f32 + 0.5 - half) / half;
                    let r = (dx * dx + dy * dy).sqrt();
                    let edge = 0.55 + 0.45 * (2.5 * dy.atan2(dx)).cos().abs();
                    if r < 0.3 { 'c' } else if r <= edge { 'p' } else { '.' }
                })
                .collect()
        })
        .collect()
}

impl Ocean {
    fn new(r: &mut Rng) -> Self {
        let mut sand = vec![String::new(), String::new(), String::new()];
        for _ in 0..170 {
            sand[0].push(if r.n(10) < 3 { 's' } else { '.' });
            sand[1].push(if r.n(12) == 0 { 'd' } else { 's' });
            sand[2].push('s');
        }
        let flowers = [("#FF7DD3FC", 9), ("#FFF9A8D4", 11), ("#FF86EFAC", 13), ("#FFC4B5FD", 9)]
            .iter()
            .map(|(pc, n)| {
                (Sprite::new(&flower_art(*n)), cols(&[('p', pc), ('c', "#FFFEF9C3")]), *n as f32 * 1.6, None,
                 0.02 + 0.12 * r.f(), 0.06 + 0.08 * r.f(), r.f() * 6.28)
            })
            .collect();
        let kelp = [(0.31f32, 14usize), (0.36, 10), (0.62, 12), (0.74, 16)]
            .iter()
            .map(|&(fx, n)| {
                let rows: Vec<String> = (0..n)
                    .map(|row| {
                        let pos = (1.5 + 1.2 * (row as f32 * 0.8 + fx * 20.0).sin()).round() as usize;
                        let leaf = if row % 4 == 1 { "l" } else { "." };
                        format!("{}kk{}{}", ".".repeat(pos), leaf, ".".repeat(3usize.saturating_sub(pos)))
                    })
                    .collect();
                (Sprite::new(&rows), fx, n as f32 * OCEAN_PX, r.f() * 6.28)
            })
            .collect();
        Ocean {
            beams: [(0.12, 18.0), (0.38, 26.0), (0.6, 14.0), (0.84, 22.0)].iter().map(|&(fx, bw)| (fx, bw, r.f() * 6.28)).collect(),
            bubbles: (0..14).map(|_| [0.0, -99.0, 0.0, 0.0, 3.0 + r.n(5) as f32]).collect(),
            flowers,
            sand: Sprite::new(&sand),
            star: Sprite::new(&["..o..", "ooooo", ".ooo.", ".o.o."]),
            kelp,
            fish: vec![
                Fish { sprite: Sprite::new(&["...yyyy....", ".yyybyyb.yy", "yeyybyybyyy", ".yyybyyb.yy", "...yyyy...."]),
                       cols: cols(&[('y', "#FFFACC15"), ('b', "#FF38BDF8"), ('e', "#FF0F172A")]), w: 11.0 * OCEAN_PX, dir: -1.0, v: 0.55, x: None, fy: 0.3, ph: 0.0 },
                Fish { sprite: Sprite::new(&[".p.ppp..", "ppppppep", ".p.pppp."]),
                       cols: cols(&[('p', "#FFFB7185"), ('e', "#FF0F172A")]), w: 8.0 * OCEAN_PX, dir: 1.0, v: 0.8, x: None, fy: 0.5, ph: 0.0 },
            ],
            bell: Sprite::new(&["...jjj...", ".jjjjjjj.", "jjhjjjjjj", "jjjjjjjjj"]),
            legs: [Sprite::new(&[".j.j.j.j.", "j.j.j.j.."]), Sprite::new(&[".j.j.j.j.", "..j.j.j.j"])],
        }
    }

    fn step(&mut self, t: i64, r: &mut Rng, sw: f32, sh: f32, w: f32, h: f32, f: &mut SceneFrame) {
        let tf = t as f32;
        // Light from the surface: a glow along the top and slanting beams
        for k in 0..7 {
            let a = 0.16 * (1.0 - k as f32 / 7.0);
            f.back.push(Op::Rect(0.0, k as f32 * 10.0, w, 10.0, Color::argb((a * 255.0) as u8, 0x67, 0xE8, 0xF9)));
        }
        for &(fx, bw, ph) in &self.beams {
            let op = 0.6 + 0.4 * (tf / 25.0 + ph).sin();
            let skew = (-20.0 + 4.0 * (tf / 60.0 + ph).sin()).to_radians().tan();
            let x = fx * w;
            for k in 0..8 {
                let (y0, y1) = (k as f32 * 40.0, (k + 1) as f32 * 40.0);
                let a = 0.05 * op * (1.0 - k as f32 / 8.0);
                f.back.push(Op::Poly(vec![(x + y0 * skew, y0), (x + bw + y0 * skew, y0), (x + bw + y1 * skew, y1), (x + y1 * skew, y1)],
                    Color::argb((a * 255.0) as u8, 0xE0, 0xF2, 0xFE)));
            }
        }
        // Bubbles rising, wobbling
        for b in self.bubbles.iter_mut() {
            if b[1] < -10.0 {
                b[0] = r.f() * w;
                b[1] = if b[1] < -50.0 { r.f() * h } else { h + 5.0 };
                b[2] = 0.35 + 0.6 * r.f();
                b[3] = r.f() * 6.28;
            }
            b[1] -= b[2];
            f.back.push(Op::Ring(b[0] + 2.0 * (tf / 8.0 + b[3]).sin() + b[4] / 2.0, b[1] + b[4] / 2.0, b[4] / 2.0, hx("#99E0F2FE")));
        }

        // The sky row: flowers drifting like clouds, sand, kelp, fish and a jellyfish
        for fl in self.flowers.iter_mut() {
            let x = fl.3.unwrap_or_else(|| r.f() * sw) + fl.5;
            let x = if x > sw { -fl.2 } else { x };
            fl.3 = Some(x);
            fl.0.draw(&mut f.sky, x.round(), (fl.4 * sh + 3.0 * (tf / 40.0 + fl.6).sin()).round(), 1.6, &fl.1, 0.6);
        }
        let floor = sh - 3.0 * OCEAN_PX;
        self.sand.draw(&mut f.sky, 0.0, floor, OCEAN_PX, &cols(&[('s', "#CCE2C98F"), ('d', "#CCB8975F")]), 1.0);
        self.star.draw(&mut f.sky, (sw * 0.52).round(), floor - 3.0 * OCEAN_PX, OCEAN_PX, &cols(&[('o', "#FFFB923C")]), 1.0);
        let kc = cols(&[('k', "#FF15803D"), ('l', "#FF4ADE80")]);
        for (sp, fx, kh, ph) in &self.kelp {
            let skew = (9.0 * (tf / 14.0 + ph).sin()).to_radians().tan();
            sp.draw_xy(&mut f.sky, (sw * fx).round(), floor + OCEAN_PX - kh, OCEAN_PX, OCEAN_PX, skew, &kc, 0.85);
        }
        for fi in self.fish.iter_mut() {
            if fi.x.is_none() {
                fi.x = Some(if fi.dir < 0.0 { sw + sw * r.f() } else { -fi.w - sw * r.f() });
                fi.fy = 0.15 + 0.4 * r.f();
                fi.ph = r.f() * 6.28;
            }
            let x = fi.x.unwrap() + fi.dir * fi.v;
            if (fi.dir < 0.0 && x < -fi.w) || (fi.dir > 0.0 && x > sw) {
                fi.x = None;
                continue;
            }
            fi.x = Some(x);
            fi.sprite.draw(&mut f.sky, x.round(), (fi.fy * sh + 1.5 * (tf / 10.0 + fi.ph).sin()).round(), OCEAN_PX, &fi.cols, 1.0);
        }
        let pulse = (tf / 4.0).sin().max(0.0);
        let (jx, jy) = ((sw * (0.5 + 0.1 * (tf / 220.0).sin())).round(), (sh * 0.12 + 3.0 * (tf / 18.0).sin()).round());
        let (sx, sy) = (1.0 + 0.08 * pulse, 1.0 - 0.15 * pulse);
        // The bell scales round its bottom middle
        let (bw, bh) = (9.0 * OCEAN_PX, 4.0 * OCEAN_PX);
        self.bell.draw_xy(&mut f.sky, jx + bw / 2.0 * (1.0 - sx), jy + bh * (1.0 - sy), OCEAN_PX * sx, OCEAN_PX * sy, 0.0,
            &cols(&[('j', "#D9F0ABFC"), ('h', "#FFFFFFFF")]), 1.0);
        self.legs[((tf / 4.0).floor() as i64 % 2) as usize].draw(&mut f.sky, jx, jy + 4.0 * OCEAN_PX, OCEAN_PX, &cols(&[('j', "#B3F0ABFC")]), 1.0);
    }
}

// --------------------------------------------------------------------- engine ----

pub struct SceneEngine {
    rng: Rng,
    halloween: Option<Halloween>,
    christmas: Option<Christmas>,
    cyberpunk: Option<Cyberpunk>,
    space: Option<Space>,
    ocean: Option<Ocean>,
}

impl SceneEngine {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7) | 1;
        SceneEngine { rng: Rng(seed), halloween: None, christmas: None, cyberpunk: None, space: None, ocean: None }
    }

    /// One tick of a scene. `sky_y`: where the sky row sits on the card; `asleep`: Clawd's
    /// mood is sleep (the Cyberpunk secret waits for it).
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, id: &str, t: i64, sw: f32, sh: f32, w: f32, h: f32, sky_y: f32, asleep: bool, lang: &str) -> SceneFrame {
        let mut f = SceneFrame { relic_k: -1, ..Default::default() };
        let r = &mut self.rng;
        match id {
            "halloween" => self.halloween.get_or_insert_with(|| Halloween::new(r)).step(t, r, sw, sh, w, h, &mut f),
            "christmas" => self.christmas.get_or_insert_with(|| Christmas::new(r)).step(t, r, sw, sh, w, h, &mut f),
            "cyberpunk" => self.cyberpunk.get_or_insert_with(|| Cyberpunk::new(r)).step(t, r, sw, sh, w, h, sky_y, asleep, lang, &mut f),
            "space" => self.space.get_or_insert_with(|| Space::new(r)).step(t, r, sw, sh, w, h, &mut f),
            "ocean" => self.ocean.get_or_insert_with(|| Ocean::new(r)).step(t, r, sw, sh, w, h, &mut f),
            _ => {}
        }
        // A secret cut short by switching theme must not leave its layer up
        if id != "halloween" {
            if let Some(hw) = self.halloween.as_mut() {
                hw.scare = -1;
            }
        }
        if id != "cyberpunk" {
            if let Some(c) = self.cyberpunk.as_mut() {
                c.relic = -1;
                c.jx = 0.0;
            }
        }
        f
    }

    /// Starts a secret now, for testing and screenshots.
    pub fn force_secret(&mut self, id: &str) {
        let r = &mut self.rng;
        match id {
            "halloween" => self.halloween.get_or_insert_with(|| Halloween::new(r)).scare = 0,
            "cyberpunk" => self.cyberpunk.get_or_insert_with(|| Cyberpunk::new(r)).relic = 0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scene_draws_on_its_layers() {
        let mut e = SceneEngine::new();
        for id in ["halloween", "christmas", "cyberpunk", "space", "ocean"] {
            let mut most = (0, 0);
            for t in 0..400 {
                let f = e.step(id, t, 252.0, 48.0, 276.0, 420.0, 60.0, false, "en");
                most = (most.0.max(f.back.len()), most.1.max(f.sky.len()));
            }
            assert!(most.0 > 10 && most.1 > 20, "{} drew back {} sky {}", id, most.0, most.1);
        }
    }

    #[test]
    fn secrets_run_their_course() {
        let mut e = SceneEngine::new();
        e.force_secret("halloween");
        let mut acts = Vec::new();
        let mut tops = 0;
        for t in 0..80 {
            let f = e.step("halloween", t, 252.0, 48.0, 276.0, 420.0, 60.0, false, "en");
            tops = tops.max(f.top.len());
            acts.extend(f.mascot_act);
        }
        assert!(tops > 50, "the face is drawn");
        assert_eq!(acts, vec!["jump"]);
        e.force_secret("cyberpunk");
        let mut texts = 0;
        let mut acts = Vec::new();
        let (mut jacked, mut haywire, mut last_k) = (0, 0, -1);
        for t in 0..120 {
            let f = e.step("cyberpunk", t, 252.0, 48.0, 276.0, 420.0, 60.0, true, "en");
            texts += f.top.iter().filter(|o| matches!(o, Op::Text(..))).count();
            acts.extend(f.mascot_act);
            jacked += f.jack as i32;
            haywire += (f.haywire > 0.0) as i32;
            last_k = last_k.max(f.relic_k);
        }
        assert!(texts > 50);
        assert_eq!(acts, vec!["wave"]);
        assert!(jacked > 30 && haywire > 90 && last_k == RELIC_LEN - 1);
        // Over: no haywire, no Netrunner, not playing
        let f = e.step("cyberpunk", 200, 252.0, 48.0, 276.0, 420.0, 60.0, true, "en");
        assert!(f.haywire == 0.0 && !f.jack && f.relic_k == -1);
        // Switched away halfway: nothing left on top
        e.force_secret("halloween");
        e.step("halloween", 1, 252.0, 48.0, 276.0, 420.0, 60.0, false, "en");
        let f = e.step("ocean", 2, 252.0, 48.0, 276.0, 420.0, 60.0, false, "en");
        assert!(f.top.is_empty());
    }

    #[test]
    fn sprites_merge_runs() {
        let s = Sprite::new(&["aab.", "...c"]);
        assert_eq!((s.w, s.h, s.runs.len()), (4, 2, 3));
        let mut ops = Vec::new();
        s.draw(&mut ops, 10.0, 20.0, 2.0, &[(b'a', hx("#FF112233"))], 1.0);
        assert!(matches!(ops[0], Op::Rect(x, y, w, h, _) if x == 10.0 && y == 20.0 && w == 4.0 && h == 2.0));
        assert_eq!(hx("#80112233").a, 0x80);
        assert_eq!(hx("#112233").a, 0xFF);
    }
}
