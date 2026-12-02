// 7-day Usage History & Weighted Top Projects Scanner.
// Compatible 1:1 with usage-history.json (`{"apps":{"claude":[[unix_min, 5h, week], ...]}}`).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use regex::Regex;

use crate::config::user_home_dir;
use crate::i18n::{tr, tr_fmt, weekday_short};
use crate::jsonl::open_shared_read;
use crate::providers::ProviderSnapshot;

pub const HIST_KEEP_DAYS: i64 = 8;
pub const HIST_STEP_MINUTES: i64 = 5;
pub const HIST_GAP_MINUTES: i64 = 20;
pub const HIST_CHART_HEIGHT: f32 = 44.0;

pub fn unix_minute_now() -> i64 {
    Local::now().timestamp() / 60
}

pub fn local_from_unix_minute(m: i64) -> DateTime<Local> {
    Local
        .timestamp_opt(m * 60, 0)
        .single()
        .unwrap_or_else(Local::now)
}

#[derive(Clone, Debug, Default)]
pub struct ChartGeometry {
    pub day_lines: Vec<f32>,
    pub day_labels: Vec<(f32, f32, String)>, // (x, width, label)
    pub session_runs: Vec<Vec<(f32, f32)>>,
    pub week_runs: Vec<Vec<(f32, f32)>>,
    pub has_samples: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectShare {
    pub name: String,
    pub path: String,
    pub share_pct: f32,
}

#[derive(Clone, Debug, Default)]
struct ProjFileCache {
    pos: u64,
    ids: HashSet<String>,
    dir_name: String,
    cwd: Option<String>,
    weights_by_hour: HashMap<i64, f64>,
}

#[derive(Clone, Debug, Default)]
struct ProjScanResult {
    totals: HashMap<String, f64>,
    hours: HashMap<i64, HashMap<String, f64>>,
    paths: HashMap<String, String>,
}

#[derive(Default)]
struct SharedProjState {
    cache: HashMap<PathBuf, ProjFileCache>,
    result: Option<ProjScanResult>,
    busy: bool,
    last_scan: Option<Instant>,
}

pub struct HistoryManager {
    pub path: PathBuf,
    pub samples: HashMap<String, Vec<[i64; 3]>>,
    proj_shared: Arc<Mutex<SharedProjState>>,
}

impl HistoryManager {
    pub fn new(root: &Path, smoke: bool) -> Self {
        let path = if smoke {
            std::env::temp_dir().join(format!("aiw-history-{}.json", std::process::id()))
        } else {
            root.join("usage-history.json")
        };
        let mut mgr = Self {
            path,
            samples: HashMap::new(),
            proj_shared: Arc::new(Mutex::new(SharedProjState::default())),
        };
        mgr.load();
        mgr
    }

    pub fn load(&mut self) {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(j) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        let Some(apps) = j.get("apps").and_then(|v| v.as_object()) else {
            return;
        };
        for (app_id, arr_val) in apps {
            let Some(arr) = arr_val.as_array() else {
                continue;
            };
            let list = self.samples.entry(app_id.clone()).or_default();
            list.clear();
            for item in arr {
                if let Some(triple) = item.as_array() {
                    if triple.len() >= 3 {
                        let t = triple[0].as_i64().unwrap_or(0);
                        let s = triple[1].as_i64().unwrap_or(-1);
                        let w = triple[2].as_i64().unwrap_or(-1);
                        list.push([t, s, w]);
                    }
                }
            }
        }
    }

    pub fn save(&mut self) {
        let cutoff = unix_minute_now() - HIST_KEEP_DAYS * 1440;
        let mut app_parts = Vec::new();
        let mut keys: Vec<String> = self.samples.keys().cloned().collect();
        keys.sort();
        for id in keys {
            let Some(list) = self.samples.get_mut(&id) else {
                continue;
            };
            list.retain(|row| row[0] >= cutoff);
            let rows: Vec<String> = list
                .iter()
                .map(|r| format!("[{},{},{}]", r[0], r[1], r[2]))
                .collect();
            app_parts.push(format!("\"{}\":[{}]", id, rows.join(",")));
        }
        let body = format!("{{\"apps\":{{{}}}}}", app_parts.join(","));
        let tmp = PathBuf::from(format!("{}.tmp", self.path.display()));
        if std::fs::write(&tmp, body.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    pub fn add_sample(&mut self, app_id: &str, five: Option<i32>, week: Option<i32>, at_min: i64) -> bool {
        let s = five.map(|v| v as i64).unwrap_or(-1);
        let w = week.map(|v| v as i64).unwrap_or(-1);
        if s < 0 && w < 0 {
            return false;
        }
        let list = self.samples.entry(app_id.to_string()).or_default();
        if let Some(&last) = list.last() {
            if last[1] == s && last[2] == w && (at_min - last[0]) < HIST_STEP_MINUTES {
                return false;
            }
            if at_min < last[0] {
                return false;
            }
        }
        list.push([at_min, s, w]);
        true
    }

    pub fn update_from_snapshots(&mut self, snapshots: &[ProviderSnapshot]) {
        let now_min = unix_minute_now();
        let mut changed = false;
        for sn in snapshots {
            if sn.is_estimate || (sn.pct_5h.is_none() && sn.pct_week.is_none()) {
                continue;
            }
            if self.add_sample(&sn.id, sn.pct_5h, sn.pct_week, now_min) {
                changed = true;
            }
        }
        if changed {
            self.save();
        }
    }

    pub fn maybe_scan_projects(&self) {
        let should_run = if let Ok(mut g) = self.proj_shared.lock() {
            if g.busy {
                false
            } else if let Some(prev) = g.last_scan {
                if prev.elapsed() < Duration::from_secs(15 * 60) {
                    false
                } else {
                    g.busy = true;
                    g.last_scan = Some(Instant::now());
                    true
                }
            } else {
                g.busy = true;
                g.last_scan = Some(Instant::now());
                true
            }
        } else {
            false
        };

        if should_run {
            let shared = Arc::clone(&self.proj_shared);
            thread::spawn(move || {
                let mut cache = shared.lock().map(|g| g.cache.clone()).unwrap_or_default();
                let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| user_home_dir().join(".claude"));
                let root = claude_dir.join("projects");
                let since_min = unix_minute_now() - 7 * 1440;
                let res = scan_claude_projects(&root, &mut cache, since_min);
                if let Ok(mut g) = shared.lock() {
                    g.cache = cache;
                    g.result = Some(res);
                    g.busy = false;
                }
            });
        }
    }

    pub fn build_chart(&self, app_id: &str, width: f32, lang: &str) -> ChartGeometry {
        let h = HIST_CHART_HEIGHT;
        let t1 = unix_minute_now();
        let t0 = t1 - 7 * 1440;
        let span = (t1 - t0).max(1) as f32;

        let mut day_lines = Vec::new();
        let mut day_labels = Vec::new();

        let start_dt = local_from_unix_minute(t0);
        let mut day = Local
            .with_ymd_and_hms(start_dt.year(), start_dt.month(), start_dt.day(), 0, 0, 0)
            .single()
            .unwrap_or(start_dt)
            + chrono::Duration::days(1);
        let now_dt = Local::now();
        let mut prev_x = 0.0f32;

        loop {
            let x = if day < now_dt {
                width * (((day.timestamp() / 60) - t0) as f32 / span)
            } else {
                width
            };
            let prev_day = day - chrono::Duration::days(1);
            let wd_name = weekday_short(lang, prev_day.weekday().num_days_from_monday()).to_string();
            if x - prev_x >= 14.0 {
                day_labels.push((prev_x, x - prev_x, wd_name));
            }
            if day >= now_dt {
                break;
            }
            day_lines.push(x);
            prev_x = x;
            day += chrono::Duration::days(1);
        }

        let empty = Vec::new();
        let samples = self.samples.get(app_id).unwrap_or(&empty);

        let build_runs = |col_idx: usize| -> Vec<Vec<(f32, f32)>> {
            let mut runs: Vec<Vec<(f32, f32)>> = Vec::new();
            let mut cur: Vec<(f32, f32)> = Vec::new();
            let mut prev_t: Option<i64> = None;

            let flush = |cur: &mut Vec<(f32, f32)>, runs: &mut Vec<Vec<(f32, f32)>>| {
                if !cur.is_empty() {
                    if cur.len() == 1 {
                        let p = cur[0];
                        cur.push((p.0 + 1.0, p.1));
                    }
                    runs.push(std::mem::take(cur));
                }
            };

            for s in samples {
                if s[0] < t0 {
                    continue;
                }
                let v = s[col_idx];
                if v < 0 || prev_t.map(|pt| s[0] - pt > HIST_GAP_MINUTES).unwrap_or(false) {
                    flush(&mut cur, &mut runs);
                }
                prev_t = Some(s[0]);
                if v >= 0 {
                    let px = width * ((s[0] - t0) as f32 / span);
                    let py = 1.0 + (h - 2.0) * (1.0 - (v.min(100) as f32 / 100.0));
                    cur.push((px, py));
                }
            }
            flush(&mut cur, &mut runs);
            runs
        };

        ChartGeometry {
            day_lines,
            day_labels,
            session_runs: build_runs(1),
            week_runs: build_runs(2),
            has_samples: !samples.is_empty(),
        }
    }

    pub fn hover_caption(&self, app_id: &str, x: f32, width: f32, lang: &str) -> String {
        let t1 = unix_minute_now();
        let t0 = t1 - 7 * 1440;
        let clamped = x.clamp(0.0, width.max(1.0));
        let t = t0 + (((t1 - t0) as f32 * (clamped / width.max(1.0))) as i64);
        let dt = local_from_unix_minute(t);
        let wd = weekday_short(lang, dt.weekday().num_days_from_monday());
        let mut parts = vec![format!("{} {:02}:{:02}", wd, dt.hour(), dt.minute())];

        if let Some(samples) = self.samples.get(app_id) {
            let mut lo = 0isize;
            let mut hi = samples.len() as isize - 1;
            let mut hit: Option<[i64; 3]> = None;
            while lo <= hi {
                let mid = (lo + hi) / 2;
                let row = samples[mid as usize];
                if row[0] <= t {
                    hit = Some(row);
                    lo = mid + 1;
                } else {
                    hi = mid - 1;
                }
            }
            if let Some(row) = hit.filter(|r| t - r[0] <= HIST_GAP_MINUTES) {
                if row[1] >= 0 {
                    parts.push(tr_fmt(lang, "5h {0}%", &[&row[1].to_string()]));
                }
                if row[2] >= 0 {
                    parts.push(tr_fmt(lang, "week {0}%", &[&row[2].to_string()]));
                }
            } else {
                parts.push(tr(lang, "no data").to_string());
            }
        } else {
            parts.push(tr(lang, "no data").to_string());
        }

        if app_id == "claude" {
            if let Ok(g) = self.proj_shared.lock() {
                if let Some(ref res) = g.result {
                    let hr = t / 60;
                    if let Some(by_name) = res.hours.get(&hr) {
                        if let Some((best_name, _)) = by_name
                            .iter()
                            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                        {
                            parts.push(best_name.clone());
                        }
                    }
                }
            }
        }

        parts.join("  ·  ")
    }

    pub fn top_projects(&self) -> Option<Vec<ProjectShare>> {
        let g = self.proj_shared.lock().ok()?;
        let res = g.result.as_ref()?;
        let sum: f64 = res.totals.values().sum();
        if sum <= 0.0 {
            return Some(Vec::new());
        }
        let mut items: Vec<(&String, &f64)> = res.totals.iter().collect();
        items.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
        let out = items
            .into_iter()
            .take(4)
            .map(|(k, v)| ProjectShare {
                name: k.clone(),
                path: res.paths.get(k).cloned().unwrap_or_default(),
                share_pct: (100.0 * (*v) / sum) as f32,
            })
            .collect();
        Some(out)
    }
}

fn scan_claude_projects(
    root: &Path,
    cache: &mut HashMap<PathBuf, ProjFileCache>,
    since_min: i64,
) -> ProjScanResult {
    static RX_CWD: OnceLock<Regex> = OnceLock::new();
    static RX_ID: OnceLock<Regex> = OnceLock::new();
    static RX_MOD: OnceLock<Regex> = OnceLock::new();
    static RX_TS: OnceLock<Regex> = OnceLock::new();
    static RX_IN: OnceLock<Regex> = OnceLock::new();
    static RX_CC: OnceLock<Regex> = OnceLock::new();
    static RX_CR: OnceLock<Regex> = OnceLock::new();
    static RX_OUT: OnceLock<Regex> = OnceLock::new();

    let rx_cwd = RX_CWD.get_or_init(|| Regex::new(r#""cwd":"((?:[^"\\]|\\.)*)""#).unwrap());
    let rx_id = RX_ID.get_or_init(|| Regex::new(r#""id":"(msg_[^"]+)""#).unwrap());
    let rx_mod = RX_MOD.get_or_init(|| Regex::new(r#""model":"([^"]+)""#).unwrap());
    let rx_ts = RX_TS.get_or_init(|| Regex::new(r#""timestamp":"([^"]+)""#).unwrap());
    let rx_in = RX_IN.get_or_init(|| Regex::new(r#""input_tokens":(\d+)"#).unwrap());
    let rx_cc = RX_CC.get_or_init(|| Regex::new(r#""cache_creation_input_tokens":(\d+)"#).unwrap());
    let rx_cr = RX_CR.get_or_init(|| Regex::new(r#""cache_read_input_tokens":(\d+)"#).unwrap());
    let rx_out = RX_OUT.get_or_init(|| Regex::new(r#""output_tokens":(\d+)"#).unwrap());

    let prices: &[(&str, f64)] = &[
        ("fable", 10.0),
        ("mythos", 10.0),
        ("opus-5-5", 4.0),
        ("opus", 5.0),
        ("sonnet-5", 2.0),
        ("sonnet", 3.0),
        ("haiku-5", 0.1),
        ("haiku", 1.0),
    ];

    let from_sys = UNIX_EPOCH + Duration::from_secs((since_min.max(0) as u64) * 60);
    let first_hour = since_min / 60;
    let mut seen = HashSet::new();

    if let Ok(rd) = std::fs::read_dir(root) {
        for pd_entry in rd.flatten() {
            if !pd_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir_name = pd_entry.file_name().to_string_lossy().to_string();
            let mut files = Vec::new();
            crate::providers::walk_jsonl_files(&pd_entry.path(), &mut files);
            for (f_path, mtime) in files {
                if mtime < from_sys {
                    continue;
                }
                seen.insert(f_path.clone());
                let len = std::fs::metadata(&f_path).map(|m| m.len()).unwrap_or(0);
                let reset = cache.get(&f_path).map(|c| len < c.pos).unwrap_or(true);
                if reset {
                    cache.insert(
                        f_path.clone(),
                        ProjFileCache {
                            pos: 0,
                            ids: HashSet::new(),
                            dir_name: dir_name.clone(),
                            cwd: None,
                            weights_by_hour: HashMap::new(),
                        },
                    );
                }
                let Some(c) = cache.get_mut(&f_path) else {
                    continue;
                };
                if len == c.pos {
                    continue;
                }
                let Ok(mut fs) = open_shared_read(&f_path) else {
                    continue;
                };
                if fs.seek(SeekFrom::Start(c.pos)).is_err() {
                    continue;
                }
                let mut buf = Vec::new();
                if fs.read_to_end(&mut buf).is_err() {
                    continue;
                }
                let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else {
                    continue;
                };
                let slice = &buf[..=last_nl];
                c.pos += slice.len() as u64;
                let text = String::from_utf8_lossy(slice);
                for line in text.split('\n') {
                    if c.cwd.is_none() {
                        if let Some(m) = rx_cwd.captures(line) {
                            c.cwd = Some(m[1].replace("\\\\", "\\"));
                        }
                    }
                    if !line.contains("\"usage\":{\"input_tokens\"") {
                        continue;
                    }
                    if let Some(m_id) = rx_id.captures(line) {
                        if !c.ids.insert(m_id[1].to_string()) {
                            continue;
                        }
                    }
                    let model = rx_mod
                        .captures(line)
                        .and_then(|m| m.get(1))
                        .map(|m| m.as_str())
                        .unwrap_or("");
                    if model == "<synthetic>" {
                        continue;
                    }
                    let Some(m_ts) = rx_ts.captures(line) else {
                        continue;
                    };
                    let Ok(at) = DateTime::parse_from_rfc3339(&m_ts[1]) else {
                        continue;
                    };
                    let hour = at.timestamp() / 3600;
                    if hour < first_hour {
                        continue;
                    }
                    let mut price = 3.0;
                    for &(pat, pr) in prices {
                        if model.contains(pat) {
                            price = pr;
                            break;
                        }
                    }
                    let mut tok = 0.0;
                    if let Some(m) = rx_in.captures(line) {
                        tok += 1.0 * m[1].parse::<f64>().unwrap_or(0.0);
                    }
                    if let Some(m) = rx_cc.captures(line) {
                        tok += 1.25 * m[1].parse::<f64>().unwrap_or(0.0);
                    }
                    if let Some(m) = rx_cr.captures(line) {
                        tok += 0.1 * m[1].parse::<f64>().unwrap_or(0.0);
                    }
                    if let Some(m) = rx_out.captures(line) {
                        tok += 5.0 * m[1].parse::<f64>().unwrap_or(0.0);
                    }
                    *c.weights_by_hour.entry(hour).or_insert(0.0) += price * tok;
                }
            }
        }
    }

    cache.retain(|k, _| seen.contains(k));

    let mut cwds: HashMap<String, String> = HashMap::new();
    for c in cache.values() {
        if let Some(ref cwd) = c.cwd {
            cwds.entry(c.dir_name.clone()).or_insert_with(|| cwd.clone());
        }
    }
    let user_home = user_home_dir().to_string_lossy().trim_end_matches('\\').to_string();
    let mut out = ProjScanResult::default();
    for c in cache.values() {
        let cwd = cwds
            .get(&c.dir_name)
            .cloned()
            .unwrap_or_else(|| c.dir_name.clone());
        let trimmed = cwd.trim_end_matches('\\');
        let name = if trimmed.eq_ignore_ascii_case(&user_home) {
            "~".to_string()
        } else {
            Path::new(trimmed)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&cwd)
                .to_string()
        };
        out.paths.insert(name.clone(), cwd);
        for (&h, &w) in &c.weights_by_hour {
            if h < first_hour {
                continue;
            }
            *out.totals.entry(name.clone()).or_insert(0.0) += w;
            *out.hours
                .entry(h)
                .or_default()
                .entry(name.clone())
                .or_insert(0.0) += w;
        }
    }
    out
}
