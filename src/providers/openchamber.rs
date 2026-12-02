// Provider: OpenChamber (native read-only rusqlite query against ~/.local/share/opencode/opencode.db
// + live instance PIDs in ~/.config/openchamber/run/instances/<pid>).

use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use crate::config::{format_compact_tokens, user_home_dir, Config};
use crate::i18n::{tr, tr_fmt};
use crate::providers::{format_model_short_name, ProcEntry, ProviderSnapshot};

#[derive(Clone, Debug, Default)]
struct OcDbStats {
    sessions_today: usize,
    cost_today: f64,
    tok_today: i64,
    diffs_today: i32,
    busy_count: u32,
    latest_model: String,
    recent_models: Vec<String>,
}

fn query_opencode_db() -> Option<OcDbStats> {
    let db_path = user_home_dir()
        .join(".local")
        .join("share")
        .join("opencode")
        .join("opencode.db");
    if !db_path.is_file() {
        return Some(OcDbStats::default());
    }
    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(250));

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let day_cutoff = now_ms - 86_400_000;
    let recent_cutoff = now_ms - 15 * 60 * 1000;

    let mut stats = OcDbStats::default();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(cost, 0.0), COALESCE(tokens_input, 0), COALESCE(tokens_output, 0),
                COALESCE(tokens_cache_read, 0), COALESCE(summary_diffs, 0),
                COALESCE(time_updated, 0), COALESCE(time_busy, 0), COALESCE(time_idle, 0)
         FROM session_v2
         WHERE time_updated >= ?1
         ORDER BY time_updated DESC",
    ) {
        if let Ok(rows) = stmt.query_map([day_cutoff], |row| {
            Ok((
                row.get::<_, f64>(0).unwrap_or(0.0),
                row.get::<_, i64>(1).unwrap_or(0),
                row.get::<_, i64>(2).unwrap_or(0),
                row.get::<_, i64>(3).unwrap_or(0),
                row.get::<_, i32>(4).unwrap_or(0),
                row.get::<_, i64>(5).unwrap_or(0),
                row.get::<_, i64>(6).unwrap_or(0),
                row.get::<_, i64>(7).unwrap_or(0),
            ))
        }) {
            for r in rows.flatten() {
                stats.sessions_today += 1;
                stats.cost_today += r.0;
                stats.tok_today += r.1 + r.2 + r.3;
                stats.diffs_today += r.4;
                let (t_upd, t_busy, t_idle) = (r.5, r.6, r.7);
                if t_busy > 0 && (t_idle == 0 || t_busy > t_idle) && (now_ms - t_upd) < 120_000 {
                    stats.busy_count += 1;
                }
            }
        }
    }

    if let Ok(mut stmt) = conn.prepare(
        "SELECT data, COALESCE(time_created, 0) FROM session_message
         WHERE type = 'assistant'
         ORDER BY time_created DESC LIMIT 15",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0).unwrap_or_default(),
                row.get::<_, i64>(1).unwrap_or(0),
            ))
        }) {
            let mut seen = HashSet::new();
            for (data_str, t_created) in rows.flatten() {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&data_str) {
                    let mid = j
                        .pointer("/model/id")
                        .and_then(|v| v.as_str())
                        .or_else(|| j.get("model").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    if !mid.is_empty() {
                        if stats.latest_model.is_empty() {
                            stats.latest_model = mid.to_string();
                        }
                        if (now_ms - t_created) <= recent_cutoff && seen.insert(mid.to_string()) {
                            stats.recent_models.push(mid.to_string());
                        }
                    }
                }
            }
        }
    }

    Some(stats)
}

pub struct OpenChamberProvider {
    cached: Option<OcDbStats>,
    last_query: Option<Instant>,
}

impl OpenChamberProvider {
    pub fn new() -> Self {
        Self {
            cached: None,
            last_query: None,
        }
    }

    pub fn collect(&mut self, cfg: &Config, procs: &[ProcEntry]) -> ProviderSnapshot {
        let lang = &cfg.language;
        let inst_dir = user_home_dir()
            .join(".config")
            .join("openchamber")
            .join("run")
            .join("instances");

        let mut live_instances = 0usize;
        if let Ok(rd) = std::fs::read_dir(&inst_dir) {
            for entry in rd.flatten() {
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    if let Some(name) = entry.file_name().to_str() {
                        if let Ok(pid) = name.parse::<u32>() {
                            if procs.iter().any(|p| p.pid == pid) {
                                live_instances += 1;
                            }
                        }
                    }
                }
            }
        }

        let oc_procs = procs
            .iter()
            .filter(|p| {
                p.exe_name.eq_ignore_ascii_case("openchamber.exe")
                    || p.exe_name.eq_ignore_ascii_case("opencode.exe")
            })
            .count();

        let is_active = live_instances > 0 || oc_procs > 0;
        let should_query = (is_active || self.cached.is_none())
            && self
                .last_query
                .map(|t| t.elapsed() >= Duration::from_secs(6))
                .unwrap_or(true);

        if should_query {
            self.last_query = Some(Instant::now());
            if let Some(d) = query_opencode_db() {
                self.cached = Some(d);
            }
        }

        let d = self.cached.clone().unwrap_or_default();
        let latest_mod = if d.latest_model.is_empty() {
            "OPENCODE".to_string()
        } else {
            d.latest_model.clone()
        };

        let app_cfg = cfg.app("openchamber");
        let budget = app_cfg.daily_budget_usd.max(1.0);
        let tok_target = app_cfg.daily_token_target.max(200_000);
        let tok_pct = ((d.tok_today as f64 * 100.0) / tok_target as f64)
            .round()
            .min(100.0) as i32;

        let is_estimate = d.cost_today <= 0.005;
        let (pct, disp_num, disp_unit, reset_txt) = if !is_estimate {
            let p = ((d.cost_today * 100.0) / budget).round().min(100.0) as i32;
            (
                p,
                format!("${:.2}", d.cost_today),
                format!("/${:.0}", budget),
                tr_fmt(
                    lang,
                    "{0}% of ${1} daily budget · {2} tok",
                    &[
                        &p.to_string(),
                        &format!("{:.0}", budget),
                        &format_compact_tokens(d.tok_today),
                    ],
                ),
            )
        } else {
            (
                tok_pct,
                format_compact_tokens(d.tok_today),
                " tok".to_string(),
                tr_fmt(
                    lang,
                    "{0} tokens today · {1}% of your {2} daily target",
                    &[
                        &format_compact_tokens(d.tok_today),
                        &tok_pct.to_string(),
                        &format_compact_tokens(tok_target),
                    ],
                ),
            )
        };

        let badge = if d.recent_models.len() > 1 {
            format!("FUSION · {}X", d.recent_models.len())
        } else {
            format_model_short_name(&latest_mod)
        };

        let mut sparks = Vec::new();
        let models_for_sparks: Vec<String> = if d.recent_models.is_empty() {
            vec![latest_mod.clone()]
        } else {
            d.recent_models.clone()
        };
        for rm in models_for_sparks {
            let low = rm.to_ascii_lowercase();
            let col = if low.contains("claude") || low.contains("sonnet") || low.contains("opus") || low.contains("haiku") {
                "#FFD77757"
            } else if low.contains("gpt") || low.contains("o3") || low.contains("o4") || low.contains("codex") {
                "#FF34D399"
            } else if low.contains("gemini") {
                "#FFA78BFA"
            } else {
                "#FF22D3EE"
            };
            sparks.push(col.to_string());
        }

        let sessions_txt = if live_instances > 0 {
            let b = tr_fmt(lang, "{0} instance", &[&live_instances.to_string()]);
            let t = if d.busy_count > 0 {
                tr_fmt(lang, "{0} working", &[&d.busy_count.to_string()])
            } else {
                tr(lang, "ready").to_string()
            };
            format!("{} · {}", b, t)
        } else {
            tr_fmt(lang, "{0} sessions today", &[&d.sessions_today.to_string()])
        };

        ProviderSnapshot {
            id: "openchamber".to_string(),
            short: "OC".to_string(),
            title: "OPENCHAMBER".to_string(),
            enabled: true,
            active: is_active,
            busy: d.busy_count,
            waiting: 0,
            model_badge: badge.clone(),
            is_estimate,
            pct,
            pct_5h: None,
            pct_week: None,
            pct2: None,
            reset_at: None,
            display_num: disp_num,
            display_unit: disp_unit,
            main_color: "#FFFBBF24".to_string(),
            pill_color: "#FFF59E0B".to_string(),
            reset_line: reset_txt,
            row1_lbl: tr_fmt(lang, "{0} · 24H TOKENS", &[&badge]),
            row1_val: tr_fmt(
                lang,
                "{0} tok · {1} sessions",
                &[&format_compact_tokens(d.tok_today), &d.sessions_today.to_string()],
            ),
            row1_pct: tok_pct,
            row1_color: "#FFFB923C".to_string(),
            row2_lbl: tr(lang, "REVIEW · DIFFS TODAY").to_string(),
            row2_val: tr_fmt(lang, "{0} file diffs", &[&d.diffs_today.to_string()]),
            row2_pct: (d.diffs_today * 5).min(100),
            row2_color: "#FF22D3EE".to_string(),
            sessions_txt,
            sessions_list: Vec::new(),
            status_page: String::new(),
            status_txt: tr_fmt(lang, "OpenCode DB live · {0}", &[&latest_mod]),
            day_line1: format!(
                "{} · ${:.2}",
                tr_fmt(
                    lang,
                    "{0} sessions · {1} tok",
                    &[&d.sessions_today.to_string(), &format_compact_tokens(d.tok_today)]
                ),
                d.cost_today
            ),
            day_line2: tr_fmt(
                lang,
                "Latest model: {0} · {1} diffs",
                &[&latest_mod, &d.diffs_today.to_string()],
            ),
            spark_colors: sparks,
        }
    }
}
