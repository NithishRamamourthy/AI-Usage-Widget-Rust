use crate::config::Config;
use crate::theme::{parse_hex_color, Color};
use indexmap::IndexMap;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct SkinLayer {
    pub color: Color,
    pub px: Vec<(i32, i32)>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Skin {
    pub id: String,
    pub name: String,
    pub body: Option<Color>,
    pub visor: Option<Color>,
    pub eyes: Option<Color>,
    pub accent: Option<Color>,
    pub layers: Vec<SkinLayer>,
    pub mtime: Option<SystemTime>,
}

impl Skin {
    pub fn classic() -> Self {
        Self {
            id: "classic".into(),
            name: "Classic".into(),
            body: None,
            visor: None,
            eyes: None,
            accent: None,
            layers: Vec::new(),
            mtime: None,
        }
    }
}

pub fn ensure_skin_dirs(root: &Path) {
    for sub in ["claude", "codex", "antigravity", "openchamber", "shared"] {
        let _ = fs::create_dir_all(root.join("skins").join(sub));
    }
}

pub fn parse_skin_text(id: &str, raw: &str, mtime: Option<SystemTime>) -> Option<Skin> {
    let text = raw.trim_start_matches('\u{feff}').trim_start();
    // Support both `---\nheader\n---\nart` AND `header\n---\nart` formats!
    let (header, body_part) = if let Some(after_open) = text.strip_prefix("---") {
        let after_open = after_open.trim_start_matches([' ', '\t']);
        let after_open = after_open
            .strip_prefix("\r\n")
            .or_else(|| after_open.strip_prefix('\n'))?;
        let split_idx = after_open
            .find("\n---")
            .or_else(|| after_open.find("\r\n---"))?;
        let hdr = &after_open[..split_idx];
        let rest = &after_open[split_idx + 1..];
        let rest = rest
            .trim_start_matches('\n')
            .strip_prefix("---")?
            .trim_start_matches([' ', '\t']);
        let bp = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .unwrap_or(rest);
        (hdr, bp)
    } else {
        let split_idx = text.find("\n---").or_else(|| text.find("\r\n---"))?;
        let hdr = &text[..split_idx];
        let rest = &text[split_idx + 1..];
        let rest = rest
            .trim_start_matches('\n')
            .strip_prefix("---")?
            .trim_start_matches([' ', '\t']);
        let bp = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .unwrap_or(rest);
        (hdr, bp)
    };

    let mut skin = Skin {
        id: id.to_ascii_lowercase(),
        name: id.to_string(),
        body: None,
        visor: None,
        eyes: None,
        accent: None,
        layers: Vec::new(),
        mtime,
    };

    let mut colors: IndexMap<char, Color> = IndexMap::new();
    let mut top: Option<i32> = None;

    for line in header.lines() {
        let Some((k_raw, v_raw)) = line.split_once(':') else {
            continue;
        };
        let k = k_raw.trim();
        let v = v_raw.trim();
        match k {
            "name" => {
                if !v.is_empty() {
                    skin.name = v.to_string();
                }
            }
            "body" => skin.body = parse_hex_color(v),
            "visor" => skin.visor = parse_hex_color(v),
            "eyes" => skin.eyes = parse_hex_color(v),
            "accent" => skin.accent = parse_hex_color(v),
            "top" => {
                if let Ok(t) = v.parse::<i32>() {
                    top = Some(t);
                }
            }
            _ if k.chars().count() == 1 => {
                if let (Some(ch), Some(col)) = (k.chars().next(), parse_hex_color(v)) {
                    colors.insert(ch, col);
                }
            }
            _ => {}
        }
    }

    let mut rows: Vec<&str> = body_part.lines().map(|l| l.trim_end()).collect();
    while rows.last().is_some_and(|r| r.is_empty()) {
        rows.pop();
    }
    let top_row = match top {
        Some(t) => -t,
        None => -(rows.len() as i32),
    };

    let mut by_col: IndexMap<char, Vec<(i32, i32)>> = IndexMap::new();
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.chars().take(18).enumerate() {
            if colors.contains_key(&ch) {
                by_col
                    .entry(ch)
                    .or_default()
                    .push((x as i32, top_row + y as i32));
            }
        }
    }

    for (ch, px) in by_col {
        if let Some(&color) = colors.get(&ch) {
            skin.layers.push(SkinLayer { color, px });
        }
    }

    Some(skin)
}

pub fn read_skin_file(path: &Path) -> Option<Skin> {
    let stem = path.file_stem()?.to_str()?;
    let mtime = fs::metadata(path).and_then(|m| m.modified()).ok();
    let raw = fs::read_to_string(path).ok()?;
    parse_skin_text(stem, &raw, mtime)
}

pub fn skins_for_app(root: &Path, cfg: &Config, app_id: &str) -> IndexMap<String, Skin> {
    let mut all = IndexMap::new();
    all.insert("classic".to_string(), Skin::classic());

    let mut dirs = vec![
        root.join("skins"),
        root.join("skins").join("shared"),
        root.join("skins").join(app_id),
    ];
    if let Some(ch) = cfg.clawd_home_opt() {
        dirs.push(ch.join("skins"));
    }

    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("txt"))
            .collect();
        files.sort();
        for path in files {
            if let Some(skin) = read_skin_file(&path) {
                all.insert(skin.id.clone(), skin);
            }
        }
    }
    all
}

pub fn active_skin(root: &Path, cfg: &Config, app_id: &str) -> Skin {
    let id = cfg.app(app_id).skin.trim().to_ascii_lowercase();
    if id.is_empty() || id == "classic" {
        return Skin::classic();
    }
    skins_for_app(root, cfg, app_id)
        .swap_remove(&id)
        .unwrap_or_else(Skin::classic)
}
