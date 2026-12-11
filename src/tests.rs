// Comprehensive Rust unit tests mirroring tools/unit-tests.ps1:
//   - Claude `/usage` text parser & reset date math
//   - Antigravity `agy -p /usage` tab-separated parser & expired window reset
//   - Codex `rate_limits` JSONL parser (and "--" when absent)
//   - 18-col ASCII `.txt` Skin parser + built-in 27 skins discovery
//   - Config load/save round-trip, unknown-key preservation, corrupt `.bad-<ts>` backup
//   - Incremental JSONL byte-offset scanner (partial line handling + append delta)
//   - Surgical `~/.claude/settings.json` editor (order preservation + `.clawd-bak`)

use std::io::Write;

use chrono::Local;

use crate::claude_settings::{get_claude_setting, load_claude_settings, set_claude_settings};
use crate::config::{format_compact_tokens, ConfigStore};
use crate::i18n::{tr, tr_fmt};
use crate::jsonl::JsonlStatsCache;
use crate::mascot::{build_mascot_grid, MascotFrame};
use crate::online::{is_newer_version, parse_changelog_items, parse_status_summary};
use crate::providers::antigravity::{ag_window_used, parse_agy_usage_text};
use crate::providers::claude::parse_claude_usage_text;
use crate::providers::codex::parse_codex_rate_limits;
use crate::providers::format_model_short_name;
use crate::skins::{read_skin_file, skins_for_app};
use crate::theme::{parse_hex_color, Color};

#[test]
fn test_claude_usage_parser() {
    let sample = "\
Current session: 79% used · resets Dec 1, 2:49pm (Australia/Sydney)
Current week (all models): 78% used · resets Dec 2, 12:59am (Australia/Sydney)
Current week (Sonnet): 34% used · resets Dec 4, 9:00am (Australia/Sydney)
Last 24h · 413 requests · 2 sessions
Last 7d · 1820 requests · 11 sessions
";
    let parsed = parse_claude_usage_text(sample).expect("should parse claude /usage");
    assert_eq!(parsed.session, Some(79));
    assert_eq!(parsed.week, Some(78));
    assert!(parsed.session_reset.is_some());
    assert!(parsed.week_reset.is_some());
    assert_eq!(parsed.models.len(), 1);
    assert_eq!(parsed.models[0].name, "Sonnet");
    assert_eq!(parsed.models[0].pct, 34);
    assert_eq!(parsed.req24, Some(413));
    assert_eq!(parsed.sess24, Some(2));
    assert_eq!(parsed.req7, Some(1820));
    assert_eq!(parsed.sess7, Some(11));
}

#[test]
fn test_antigravity_usage_parser() {
    let sample = "\
Gemini Models\t\tWeekly Limit Remaining\t\t65%\t2099-12-04T04:02:59Z
Gemini Models\t\tFive Hour Limit Remaining\t91%\t2020-01-01T00:00:00Z
Claude and GPT models\tWeekly Limit Remaining\t\t50%\t2099-12-07T23:07:03Z
Claude and GPT models\tFive Hour Limit Remaining\t0%\t2099-12-02T18:07:03Z
";
    let q = parse_agy_usage_text(sample).expect("should parse agy /usage");
    assert_eq!(q.groups.len(), 2);
    let gem = q.groups.get("Gemini Models").unwrap();
    assert_eq!(gem.week_used, Some(35));
    assert_eq!(gem.five_used, Some(9));
    // Expired reset window becomes 0% used
    assert_eq!(ag_window_used(gem.five_used, gem.five_reset, Local::now()), Some(0));
    assert_eq!(ag_window_used(gem.week_used, gem.week_reset, Local::now()), Some(35));

    let cg = q.groups.get("Claude and GPT models").unwrap();
    assert_eq!(cg.five_used, Some(100));
    assert_eq!(cg.week_used, Some(50));
}

#[test]
fn test_codex_rate_limits_parser() {
    let now = Local::now();
    let empty_lines = vec![r#"{"model":"gpt-5.1-codex"}"#.to_string()];
    let (m1, rl1) = parse_codex_rate_limits(&empty_lines, now);
    assert_eq!(m1, "gpt-5.1-codex");
    assert!(rl1.primary_pct.is_none());
    assert!(rl1.secondary_pct.is_none());

    let lines = vec![
        r#"{"model":"o3","rate_limits":{"primary":{"used_percent":12.4,"resets_in_seconds":900},"secondary":{"used_percent":44.8,"resets_at":1893456000}}}"#.to_string(),
    ];
    let (m2, rl2) = parse_codex_rate_limits(&lines, now);
    assert_eq!(m2, "o3");
    assert_eq!(rl2.primary_pct, Some(12));
    assert_eq!(rl2.secondary_pct, Some(45));
    assert!(rl2.primary_reset.is_some());
    assert!(rl2.secondary_reset.is_some());
}

#[test]
fn test_skin_parser_and_discovery() {
    let dir = std::env::temp_dir().join(format!("aiw-rust-test-skin-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let skin_path = dir.join("crown-test.txt");
    let content = "\
name: Royal Crown
body: #EAB308
Y: #FDE047
R: #EF4444
top: 2
---
....Y...Y...Y.....
....YYYYRYYYY.....
..................
";
    std::fs::write(&skin_path, content.as_bytes()).unwrap();
    let sk = read_skin_file(&skin_path).expect("skin should parse");
    assert_eq!(sk.id, "crown-test");
    assert_eq!(sk.name, "Royal Crown");
    assert_eq!(sk.body, Some(Color::rgb(0xEA, 0xB3, 0x08)));
    assert_eq!(sk.layers.len(), 2);
    // Top row has Y at y = -2
    let y_layer = sk.layers.iter().find(|l| l.color == Color::rgb(0xFD, 0xE0, 0x47)).unwrap();
    assert!(y_layer.px.contains(&(4, -2)));

    // The repository's own skins folder has the 27 skins
    let real_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if real_root.join("skins").is_dir() {
        let cfg = crate::config::Config::default();
        let all = skins_for_app(&real_root, &cfg, "claude");
        assert!(all.len() >= 20, "expected >=20 skins, got {}", all.len());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_config_roundtrip_and_corrupt_backup() {
    let dir = std::env::temp_dir().join(format!("aiw-rust-test-cfg-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let cfg_file = dir.join("config.json");

    // 1. Corrupt config is backed up to .bad-* and defaults load cleanly
    std::fs::write(&cfg_file, b"{broken json!!!").unwrap();
    let (mut store, mut cfg) = ConfigStore::load(cfg_file.clone());
    assert_eq!(cfg.pill_style, "terrarium");
    let has_bad = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains("config.json.bad-"));
    assert!(has_bad, "corrupt config should leave a .bad backup");

    // 2. Unknown keys are preserved across load + save
    std::fs::write(
        &cfg_file,
        br##"{"pillStyle":"rings","customFutureKey":42}"##,
    )
    .unwrap();
    let (mut store2, mut cfg2) = ConfigStore::load(cfg_file.clone());
    assert_eq!(cfg2.pill_style, "rings");
    cfg2.theme = "cyberpunk".to_string();
    store2.save(&cfg2);
    let saved_raw = std::fs::read_to_string(&cfg_file).unwrap();
    assert!(saved_raw.contains("\"customFutureKey\": 42"));
    assert!(saved_raw.contains("\"cyberpunk\""));

    let _ = (&mut store, &mut cfg);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_incremental_jsonl_scanner() {
    let dir = std::env::temp_dir().join(format!("aiw-rust-test-jsonl-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("session.jsonl");

    let mut cache = JsonlStatsCache::default();
    {
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(
            f,
            r#"{{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":500,"tool":"invoke_subagent"}}"#
        )
        .unwrap();
        // Write a half-written trailing line with NO newline
        write!(f, r#"{{"input_tokens":500,"output_tokens":100"#).unwrap();
    }

    let s1 = cache.get(&path, 2_097_152);
    assert_eq!(s1.turns, 1);
    assert_eq!(s1.tokens, 1700);
    assert_eq!(s1.subs, 1);

    // Now finish the partial line!
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, r#"}}"#).unwrap();
    }
    let s2 = cache.get(&path, 2_097_152);
    assert_eq!(s2.turns, 2);
    assert_eq!(s2.tokens, 2300);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_jsonl_counts_each_message_once_and_codex_totals_as_running() {
    let dir = std::env::temp_dir().join(format!("aiw-rust-test-jsonl2-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    // Claude Code: one line per content block, each repeating the message's usage
    let claude = dir.join("claude.jsonl");
    {
        let mut f = std::fs::File::create(&claude).unwrap();
        for block in ["thinking", "text", "tool_use"] {
            writeln!(
                f,
                r#"{{"type":"assistant","message":{{"id":"msg_01A","content":[{{"type":"{block}"}}],"usage":{{"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":0}}}}}}"#
            )
            .unwrap();
        }
        writeln!(
            f,
            r#"{{"type":"assistant","message":{{"id":"msg_01B","usage":{{"input_tokens":50,"output_tokens":10}}}}}}"#
        )
        .unwrap();
    }
    let mut cache = JsonlStatsCache::default();
    let s = cache.get(&claude, 2_097_152);
    assert_eq!(s.turns, 2);
    assert_eq!(s.tokens, 180);

    // Codex: token_count events carry the session's running totals
    let codex = dir.join("codex.jsonl");
    {
        let mut f = std::fs::File::create(&codex).unwrap();
        for (inp, out, tot) in [(1000, 200, 1200), (2500, 500, 3000), (4000, 1000, 5000)] {
            writeln!(
                f,
                r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{inp},"output_tokens":{out},"total_tokens":{tot}}},"last_token_usage":{{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}}}}}}"#
            )
            .unwrap();
        }
    }
    let s = cache.get(&codex, 2_097_152);
    assert_eq!(s.tokens, 5000);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_surgical_claude_settings_editor() {
    let _lock = crate::claude_settings::TEST_CLAUDE_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("aiw-rust-test-cc-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let settings_path = dir.join("settings.json");
    std::fs::write(
        &settings_path,
        b"{\n  \"hooks\": {\n    \"PreToolUse\": []\n  },\n  \"theme\": \"dark\"\n}\n",
    )
    .unwrap();

    std::env::set_var("CLAUDE_CONFIG_DIR", &dir);
    assert!(set_claude_settings(&[(
        "fastMode",
        Some(serde_json::Value::Bool(true))
    )]));
    let doc = load_claude_settings();
    assert!(doc.err.is_none());
    assert_eq!(
        get_claude_setting(&doc, "fastMode"),
        Some(serde_json::Value::Bool(true))
    );
    assert_eq!(
        get_claude_setting(&doc, "theme"),
        Some(serde_json::Value::String("dark".to_string()))
    );
    // First key order preserved (`hooks` remains first!)
    assert_eq!(doc.root.keys().next().map(|s| s.as_str()), Some("hooks"));
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_mascot_sprites_and_helpers() {
    let f = MascotFrame::default();
    for app in ["claude", "codex", "antigravity", "openchamber"] {
        let g = build_mascot_grid(app, &f, 0);
        let non_zero = g.iter().flatten().filter(|&&v| v != 0).count();
        assert!(non_zero > 20, "mascot {} should have visible pixels", app);
    }

    assert_eq!(format_model_short_name("claude-opus-4-6-20260501"), "OPUS 4.6");
    assert_eq!(format_model_short_name("gemini-2.5-pro"), "GEMINI 2.5 PRO");
    assert_eq!(format_compact_tokens(1_500_000), "1.5M");
    assert_eq!(format_compact_tokens(42_300), "42k");
    assert_eq!(tr("ru", "Pets"), "Питомцы");
    assert_eq!(tr_fmt("fr", "5h {0}%", &["79"]), "5 h 79 %");
    assert_eq!(parse_hex_color("#FF4ADE80"), Some(Color::argb(0xFF, 0x4A, 0xDE, 0x80)));
    assert!(is_newer_version("1.3.0", "1.2.9"));
    assert!(!is_newer_version("1.2.0", "1.2.0"));

    let chg = "## 1.0.3\n- Faster startup\n## 1.0.2\n- Fixed tray\n## 1.0.1\n- Old\n";
    let items = parse_changelog_items(chg, "1.0.1", "1.0.3");
    assert_eq!(items, vec!["Faster startup", "Fixed tray"]);

    let st_json = r#"{"status":{"indicator":"none","description":"All Claude systems operational"},"incidents":[],"components":[]}"#;
    let st = parse_status_summary(st_json).unwrap();
    assert_eq!(st.indicator, "none");
}

#[test]
fn test_cli_probe_reads_large_output_without_stalling() {
    use crate::providers::{run_cli_probe, ProbeResult};
    // ~120 KB on stdout: far more than a pipe holds, so the probe must read while it runs
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.args(["/c", "for /L %i in (1,1,3000) do @echo 0123456789012345678901234567890123456789"]);
    let start = std::time::Instant::now();
    match run_cli_probe(&mut cmd, std::time::Duration::from_secs(30), |_| {}) {
        ProbeResult::Done { stdout, .. } => assert!(stdout.len() >= 3000 * 40, "got {} bytes", stdout.len()),
        ProbeResult::TimedOut => panic!("probe stalled on a full pipe"),
        ProbeResult::SpawnFailed(e) => panic!("cmd.exe: {e}"),
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(25));
}
