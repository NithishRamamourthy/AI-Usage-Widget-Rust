// Clawd's engine for the panel: the chat and the recurring tasks.
//
// Chat: every message is one headless `claude -p` call in a conversation of its own
// (--session-id first, then --resume). Claude may look around but not change anything
// (--permission-mode default, no write tools, only read-only cmdlets allowed); changes
// come as a `run` script the user approves with a click (Run / Refine / Not now),
// reminders, list items and tasks as blocks the widget turns into files. Rules for
// Claude: chat-prompt.md.
//
// Tasks: plain files in Clawd's home (tasks\<name>.md, `every:` / `at:` / `hours:` /
// `tools:` / `model:` / `limit:` / `paused:` and the text). A due one runs as a headless
// `claude -p` with --json-schema {tell, message, summary}; only `tell` reaches the user.
// One run at a time; tasks wait while the plan's usage is at tasksMaxPercent or more.
//
// Ported from clawd-usage-winwidget (MIT): lib/chat.ps1 and lib/tasks.ps1. The state
// files (chat-state.json, tasks-state.json) are shared with the PowerShell edition.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone};
use regex::Regex;
use serde_json::{json, Value};

use crate::config::Config;
use crate::i18n::{tr, tr_fmt};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CHAT_KEEP: usize = 60;
const AUTO_CHAIN_MAX: u32 = 3;
const TASK_HISTORY_KEEP: usize = 20;
const READ_ONLY: &[&str] = &[
    "Get-PSDrive", "Get-Volume", "Get-ChildItem", "Get-Item", "Get-ItemProperty", "Get-Content", "Get-Process",
    "Get-Service", "Get-CimInstance", "Get-ScheduledTask", "Get-Date", "Test-Path", "Measure-Object",
    "Select-Object", "Sort-Object", "Where-Object", "Format-Table", "Format-List",
];
const READ_VERBS: &[&str] = &["list", "get", "read", "search", "fetch", "find", "query", "view", "show"];
// Silence is a field, not a word: small models used to say "nothing new" in a sentence.
const TASK_SCHEMA: &str = r#"{"type":"object","properties":{"tell":{"type":"boolean"},"message":{"type":"string"},"summary":{"type":"string"}},"required":["tell","message","summary"]}"#;

fn ts(t: &NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S").to_string()
}
fn parse_ts(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    NaiveDateTime::parse_from_str(&s[..s.len().min(19)], "%Y-%m-%dT%H:%M:%S")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(&s[..s.len().min(16)], "%Y-%m-%dT%H:%M").ok())
}
fn now() -> NaiveDateTime {
    Local::now().naive_local()
}
fn read_json(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------ messages ----

#[derive(Clone, Debug, PartialEq)]
pub struct RunBlock {
    pub script: String,
    pub state: String, // pending | running | done | skipped | replaced
    pub code: Option<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActBlock {
    pub state: String, // pending | approved | skipped | replaced
    pub calls: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrantBlock {
    pub task: String,
    pub rules: Vec<String>,
    pub state: String, // pending | granted | skipped | gone
}

#[derive(Clone, Debug)]
pub struct ChatMsg {
    pub role: String, // user | clawd | note | remind
    pub text: String,
    pub at: NaiveDateTime,
    pub task: Option<String>,
    pub run: Option<RunBlock>,
    pub act: Option<ActBlock>,
    pub grant: Option<GrantBlock>,
}

impl ChatMsg {
    pub fn new(role: &str, text: &str) -> Self {
        Self { role: role.into(), text: text.into(), at: now(), task: None, run: None, act: None, grant: None }
    }
}

pub struct ChatState {
    pub session_id: String,
    pub started: bool,
    pub since: Option<NaiveDateTime>,
    pub messages: Vec<ChatMsg>,
}

fn new_session_id() -> String {
    // A random v4 UUID from the OS's RNG through the system's own GUID maker
    let g = unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap_or_default();
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7]
    )
}

pub fn load_chat(path: &Path) -> ChatState {
    let mut c = ChatState { session_id: String::new(), started: false, since: None, messages: Vec::new() };
    if let Some(j) = read_json(path) {
        c.session_id = j.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        c.started = j.get("started").and_then(|v| v.as_bool()).unwrap_or(false);
        c.since = j.get("since").and_then(|v| v.as_str()).and_then(parse_ts);
        let msgs = match j.get("messages") {
            Some(Value::Array(a)) => a.clone(),
            Some(o @ Value::Object(_)) => vec![o.clone()], // one message: ConvertTo-Json writes no array
            _ => Vec::new(),
        };
        for m in msgs {
            let s = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mut msg = ChatMsg::new(&s("role"), &s("text"));
            msg.at = m.get("at").and_then(|v| v.as_str()).and_then(parse_ts).unwrap_or_default();
            msg.task = m.get("task").and_then(|v| v.as_str()).map(String::from);
            if let Some(r) = m.get("run").filter(|v| v.is_object()) {
                let mut state = r.get("state").and_then(|v| v.as_str()).unwrap_or("done").to_string();
                if state == "running" {
                    state = "done".into(); // a script cannot outlive the widget
                }
                msg.run = Some(RunBlock {
                    script: r.get("script").and_then(|v| v.as_str()).unwrap_or("").into(),
                    state,
                    code: r.get("code").and_then(|v| v.as_i64()).map(|x| x as i32),
                });
            }
            if let Some(a) = m.get("act").filter(|v| v.is_object()) {
                let calls = as_list(a.get("calls"))
                    .iter()
                    .map(|c| {
                        (
                            c.get("tool").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            c.get("input").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        )
                    })
                    .collect();
                msg.act = Some(ActBlock { state: a.get("state").and_then(|v| v.as_str()).unwrap_or("").into(), calls });
            }
            if let Some(g) = m.get("grant").filter(|v| v.is_object()) {
                msg.grant = Some(GrantBlock {
                    task: g.get("task").and_then(|v| v.as_str()).unwrap_or("").into(),
                    state: g.get("state").and_then(|v| v.as_str()).unwrap_or("").into(),
                    rules: as_list(g.get("rules")).iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                });
            }
            c.messages.push(msg);
        }
    }
    if c.session_id.is_empty() {
        c.session_id = new_session_id();
    }
    c
}

fn as_list(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    }
}

pub fn save_chat(path: &Path, c: &mut ChatState, home: &Path) {
    while c.messages.len() > CHAT_KEEP {
        c.messages.remove(0);
    }
    let msgs: Vec<Value> = c
        .messages
        .iter()
        .map(|m| {
            let mut o = json!({ "role": m.role, "text": m.text, "at": ts(&m.at) });
            if let Some(t) = &m.task {
                o["task"] = json!(t);
            }
            if let Some(r) = &m.run {
                o["run"] = json!({ "script": r.script, "state": r.state, "code": r.code });
            }
            if let Some(a) = &m.act {
                o["act"] = json!({ "state": a.state, "calls": a.calls.iter().map(|(t, i)| json!({"tool": t, "input": i})).collect::<Vec<_>>() });
            }
            if let Some(g) = &m.grant {
                o["grant"] = json!({ "task": g.task, "state": g.state, "rules": g.rules });
            }
            o
        })
        .collect();
    let j = json!({
        "sessionId": c.session_id,
        "started": c.started,
        "since": c.since.map(|s| ts(&s)).unwrap_or_else(|| "0001-01-01T00:00:00".into()),
        "messages": msgs,
    });
    let _ = std::fs::write(path, serde_json::to_string_pretty(&j).unwrap_or_default());
    write_chat_log(home, c);
}

/// The panel's conversation as a file in Clawd's home, for his own session (the phone).
fn write_chat_log(home: &Path, c: &ChatState) {
    let mut lines = vec![
        "# Chat in the widget panel".to_string(),
        String::new(),
        "The user talks to Clawd here too: in the panel of the AI Usage Widget on the PC.".into(),
        "Written by the widget, latest at the bottom; do not edit.".into(),
        String::new(),
    ];
    for m in &c.messages {
        let who = match m.role.as_str() {
            "user" => "User",
            "clawd" => "Clawd",
            "remind" => "Reminder fired",
            _ => continue,
        };
        let mut text = m.text.clone();
        if let Some(r) = &m.run {
            text += &format!("\n[proposed a script: {}{}]", r.state, r.code.map(|c| format!(", exit {}", c)).unwrap_or_default());
        }
        if let Some(a) = &m.act {
            text += &format!("\n[asked to use {}: {}]", a.calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", "), a.state);
        }
        lines.push(format!("**{}** {}", who, m.at.format("%Y-%m-%d %H:%M")));
        lines.push(text);
        lines.push(String::new());
    }
    let _ = std::fs::write(home.join("chat-log.md"), lines.join("\r\n"));
}

/// The panel shows plain text: drop markdown emphasis and inline code marks.
pub fn plain_text(s: &str) -> String {
    static B: OnceLock<Regex> = OnceLock::new();
    static C: OnceLock<Regex> = OnceLock::new();
    static N: OnceLock<Regex> = OnceLock::new();
    let s = B.get_or_init(|| Regex::new(r"\*\*(.+?)\*\*").unwrap()).replace_all(s, "$1");
    let s = C.get_or_init(|| Regex::new(r"`([^`]+)`").unwrap()).replace_all(&s, "$1");
    N.get_or_init(|| Regex::new(r"(\r?\n){3,}").unwrap()).replace_all(&s, "\n\n").trim().to_string()
}

// ------------------------------------------------------------- reply blocks ----

#[derive(Debug, PartialEq)]
pub enum BlockOp {
    Remind(NaiveDateTime, String, String), // at, repeat, text
    RemindCancel(String),
    List(String, String, String), // kind (list-add...), list, item
    Task(String, HashMap<String, String>, String),
    TaskRemove(String),
}

/// Pulls the blocks out of a reply: the text without them, a `run` script, the file
/// operations, and notes for blocks of parts turned off in Settings.
pub fn parse_reply(reply: &str, cfg: &Config) -> (String, Option<String>, Vec<BlockOp>, Vec<String>) {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        Regex::new(r"(?ms)^```(run|remind|remind-cancel|list-add|list-check|list-uncheck|list-remove|task|task-remove)[ \t]*\r?\n(.*?)^```[ \t]*$").unwrap()
    });
    let lang = cfg.language.as_str();
    let mut run = None;
    let mut ops = Vec::new();
    let mut notes = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    for c in rx.captures_iter(reply) {
        let kind = c.get(1).unwrap().as_str();
        let body = c.get(2).unwrap().as_str().trim();
        let off = if kind.starts_with("remind") && !cfg.show_reminders {
            Some("Reminders")
        } else if kind.starts_with("list-") && !cfg.show_lists {
            Some("Lists")
        } else if kind.starts_with("task") && !cfg.show_tasks {
            Some("Tasks")
        } else {
            None
        };
        if let Some(o) = off {
            if !skipped.contains(&o) {
                skipped.push(o);
                notes.push(tr_fmt(lang, "Turned off in Settings, skipped: {0}", &[tr(lang, o)]));
            }
            continue;
        }
        match kind {
            "run" => {
                if !body.is_empty() {
                    run = Some(body.to_string());
                }
            }
            "remind" => {
                for line in body.lines() {
                    let Some((when, what)) = line.split_once('|') else { continue };
                    let mut w = when.split_whitespace();
                    let Some(at) = w.next().and_then(parse_ts) else { continue };
                    let repeat = w
                        .next()
                        .map(|r| r.to_lowercase())
                        .filter(|r| ["daily", "weekly", "monthly", "yearly"].contains(&r.as_str()))
                        .unwrap_or_default();
                    ops.push(BlockOp::Remind(at, repeat, what.trim().to_string()));
                }
            }
            "remind-cancel" => {
                for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    ops.push(BlockOp::RemindCancel(line.to_string()));
                }
            }
            "task" => {
                static SEP: OnceLock<Regex> = OnceLock::new();
                let sep = SEP.get_or_init(|| Regex::new(r"(?m)^---[ \t]*\r?$\n?").unwrap());
                let mut parts = sep.splitn(body, 2);
                let (head_s, text) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let mut head = HashMap::new();
                for l in head_s.lines() {
                    if let Some((k, v)) = l.split_once(':') {
                        if k.trim().chars().all(|ch| ch.is_alphanumeric() || ch == '_') && !k.trim().is_empty() {
                            head.insert(k.trim().to_lowercase(), v.trim().to_string());
                        }
                    }
                }
                ops.push(BlockOp::Task(head.get("name").cloned().unwrap_or_default(), head, text.trim().to_string()));
            }
            "task-remove" => {
                for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    ops.push(BlockOp::TaskRemove(line.to_string()));
                }
            }
            k => {
                for line in body.lines() {
                    let Some((list, item)) = line.split_once('|') else { continue };
                    let (list, item) = (list.trim(), item.trim());
                    if !list.is_empty() && !item.is_empty() {
                        ops.push(BlockOp::List(k.to_string(), list.to_string(), item.to_string()));
                    }
                }
            }
        }
    }
    let text = plain_text(&rx.replace_all(reply, ""));
    (text, run, ops, notes)
}

/// Carries out the file operations of a reply; returns the notes for the chat.
pub fn apply_ops(ops: Vec<BlockOp>, home: &Path, lang: &str) -> Vec<String> {
    use crate::panel as p;
    let mut notes = Vec::new();
    for op in ops {
        match op {
            BlockOp::Remind(at, repeat, what) => {
                let Some(at_l) = Local.from_local_datetime(&at).earliest() else { continue };
                if p::create_reminder_file(home, at_l, &what, &repeat).is_some() {
                    let mut set = at_l.format("%Y-%m-%d %H:%M").to_string();
                    if !repeat.is_empty() {
                        set += &format!(", {}", repeat);
                    }
                    notes.push(tr_fmt(lang, "Reminder {0}: {1}", &[&set, &what]));
                }
            }
            BlockOp::RemindCancel(line) => {
                let want = line.trim().to_lowercase();
                let root = home.join("reminders");
                for r in p::load_reminders(home, &Default::default()) {
                    let rel = r.path.strip_prefix(&root).map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if rel == want || rel.trim_end_matches(".md") == want.trim_end_matches(".md") || r.text.to_lowercase() == want {
                        if std::fs::remove_file(&r.path).is_ok() {
                            notes.push(tr_fmt(lang, "Reminder cancelled: {0}", &[&r.text]));
                        }
                        break;
                    }
                }
            }
            BlockOp::List(kind, list, item) => {
                let name = list_name(home, &list);
                let ok = match kind.as_str() {
                    "list-add" => {
                        p::add_list_items(home, &name, &item);
                        true
                    }
                    "list-check" => set_list_item(home, &name, &item, Some(true)),
                    "list-uncheck" => set_list_item(home, &name, &item, Some(false)),
                    _ => set_list_item(home, &name, &item, None),
                };
                if ok {
                    let key = match kind.as_str() {
                        "list-add" => "{0}: added {1}",
                        "list-check" => "{0}: ticked {1}",
                        "list-uncheck" => "{0}: unticked {1}",
                        _ => "{0}: removed {1}",
                    };
                    notes.push(tr_fmt(lang, key, &[&name, &item]));
                }
            }
            BlockOp::Task(name, head, text) => {
                let every = head.get("every").and_then(|e| read_task_every(e));
                let at = head.get("at").and_then(|a| read_task_at(a));
                if name.trim().is_empty() || (every.is_none() && at.is_none()) || text.is_empty() {
                    notes.push(tr_fmt(lang, "Could not make task \"{0}\": needs a name, \"every\" (10m, 2h, 1d) or \"at\" (09:00) and text", &[&name]));
                    continue;
                }
                if write_task_file(home, &name, &head, &text).is_some() {
                    let when = format_when(every, at.as_deref(), lang);
                    notes.push(tr_fmt(lang, "Task \"{0}\": {1}", &[name.trim(), &when]));
                }
            }
            BlockOp::TaskRemove(name) => {
                if let Some(t) = load_tasks(home).into_iter().find(|t| t.name == name.trim()) {
                    if std::fs::remove_file(&t.path).is_ok() {
                        notes.push(tr_fmt(lang, "Task removed: {0}", &[&t.name]));
                    }
                }
            }
        }
    }
    notes
}

/// The list as the user named it, matched to an existing one regardless of case.
fn list_name(home: &Path, given: &str) -> String {
    let g = given.trim();
    crate::panel::get_list_names(home)
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(g))
        .unwrap_or_else(|| g.chars().map(|c| if "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect::<String>().trim().to_string())
}

/// Ticks (Some(true)), unticks (Some(false)) or removes (None) an item by its text.
fn set_list_item(home: &Path, list: &str, item: &str, done: Option<bool>) -> bool {
    let (mut lines, items) = crate::panel::read_list(home, list);
    let Some(it) = items.iter().find(|i| i.text.eq_ignore_ascii_case(item.trim())) else { return false };
    match done {
        Some(d) => lines[it.line_idx] = format!("- [{}] {}", if d { "x" } else { " " }, it.text),
        None => {
            lines.remove(it.line_idx);
        }
    }
    crate::panel::save_list(home, list, &lines);
    true
}

// --------------------------------------------------------------------- tasks ----

#[derive(Clone, Debug, Default)]
pub struct TaskDef {
    pub name: String,
    pub path: PathBuf,
    pub every: Option<chrono::Duration>,
    pub every_text: String,
    pub at: Option<Vec<NaiveTime>>,
    pub at_text: String,
    pub tools: Vec<String>,
    pub model: String,
    pub hours: Option<(u32, u32)>,
    pub limit: Option<u32>,
    pub paused: bool,
    pub prompt: String,
}

/// "10m", "2h", "1d", "30 мин", "2 horas"; at least two minutes.
pub fn read_task_every(s: &str) -> Option<chrono::Duration> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        Regex::new(r"^(\d+)\s*(m|min|mins|minutes?|minutos?|м|мин\w*|h|hours?|heures?|horas?|ч|час\w*|d|days?|j|jours?|d[ií]as?|д|дн\w*|день)$").unwrap()
    });
    let l = s.trim().to_lowercase();
    let c = rx.captures(&l)?;
    let n: i64 = c[1].parse().ok()?;
    let u = &c[2];
    let d = if u.starts_with('m') || u.starts_with('м') {
        chrono::Duration::minutes(n)
    } else if u.starts_with('h') || u.starts_with('ч') {
        chrono::Duration::hours(n)
    } else {
        chrono::Duration::days(n)
    };
    Some(d.max(chrono::Duration::minutes(2)))
}

/// "09:00, 18:00", "9", "9h30" -> sorted times of day; None if any is not one.
pub fn read_task_at(s: &str) -> Option<Vec<NaiveTime>> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(r"^(\d{1,2})(?:[:.h](\d{2})|h)?$").unwrap());
    let mut list = Vec::new();
    for w in s.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let c = rx.captures(&w.to_lowercase())?.iter().map(|m| m.map(|m| m.as_str().to_string())).collect::<Vec<_>>();
        let h: u32 = c[1].as_ref()?.parse().ok()?;
        let m: u32 = c[2].as_ref().map(|x| x.parse().unwrap_or(99)).unwrap_or(0);
        list.push(NaiveTime::from_hms_opt(h, m, 0)?);
    }
    if list.is_empty() {
        return None;
    }
    list.sort();
    list.dedup();
    Some(list)
}

/// "How often" as the Tasks box takes it: "10m", "every 2 hours", "каждый час", "todo dia",
/// "09:00, 18:00", "в 9:30", with hours at the end ("10m 8-23"). Returns the file's
/// (every, at, hours) fields as text.
pub fn read_task_schedule(s: &str) -> Option<(String, String, String)> {
    static RX_H: OnceLock<Regex> = OnceLock::new();
    static RX_P: OnceLock<Regex> = OnceLock::new();
    let mut s = s.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut hours = String::new();
    if let Some(c) = RX_H.get_or_init(|| Regex::new(r"\s+(\d{1,2})(?::00)?\s*-\s*(\d{1,2})(?::00)?$").unwrap()).captures(&s) {
        let (a, b): (u32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
        if a <= 24 && b <= 24 {
            hours = format!("{}-{}", a, b);
            s = s[..c.get(0).unwrap().start()].trim().to_string();
        }
    }
    let s = RX_P
        .get_or_init(|| {
            Regex::new(r"^(every|each|каждые|каждый|каждую|каждое|раз в|toutes les|tous les|chaque|a cada|cada|todos los|todas las|a las|a la|todos os|todas as|todo|toda|в|at|à|às|as)\s+").unwrap()
        })
        .replace(&s, "")
        .to_string();
    if s.is_empty() {
        return None;
    }
    let every = read_task_every(&s).or_else(|| if s.starts_with(|c: char| c.is_ascii_digit()) { None } else { read_task_every(&format!("1 {}", s)) });
    if let Some(e) = every {
        let m = e.num_minutes();
        let txt = if m % 1440 == 0 { format!("{}d", m / 1440) } else if m % 60 == 0 { format!("{}h", m / 60) } else { format!("{}m", m) };
        return Some((txt, String::new(), hours));
    }
    let at = read_task_at(&s)?;
    Some((String::new(), at.iter().map(|t| t.format("%H:%M").to_string()).collect::<Vec<_>>().join(", "), hours))
}

/// "mcp__mail, PowerShell(gh issue list:*) WebFetch(domain:github.com)": a rule's
/// parentheses may hold spaces of their own.
pub fn split_task_tools(v: &str) -> Vec<String> {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"[^\s,()]+(?:\([^)]*\))?").unwrap()).find_iter(v).map(|m| m.as_str().to_string()).collect()
}

pub fn load_tasks(home: &Path) -> Vec<TaskDef> {
    static FM: OnceLock<Regex> = OnceLock::new();
    static KV: OnceLock<Regex> = OnceLock::new();
    let fm = FM.get_or_init(|| Regex::new(r"(?s)^\s*---\s*\r?\n(.*?)\r?\n---\s*\r?\n?(.*)$").unwrap());
    let kv = KV.get_or_init(|| Regex::new(r"^\s*(\w+)\s*:\s*(.*?)\s*$").unwrap());
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(home.join("tasks")) else { return out };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "md").unwrap_or(false)).collect();
    files.sort();
    for f in files {
        let Ok(raw) = std::fs::read_to_string(&f) else { continue };
        let raw = raw.trim_start_matches('\u{feff}');
        let mut t = TaskDef {
            name: f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            path: f.clone(),
            prompt: raw.trim().to_string(),
            ..Default::default()
        };
        if let Some(c) = fm.captures(raw) {
            t.prompt = c[2].trim().to_string();
            for line in c[1].lines() {
                let Some(m) = kv.captures(line) else { continue };
                let v = m[2].to_string();
                match m[1].to_lowercase().as_str() {
                    "every" => {
                        t.every = read_task_every(&v);
                        t.every_text = v;
                    }
                    "at" => {
                        t.at = read_task_at(&v);
                        t.at_text = v;
                    }
                    "tools" => t.tools = split_task_tools(&v),
                    "model" => t.model = v,
                    "paused" => t.paused = ["yes", "true", "1", "да"].contains(&v.to_lowercase().as_str()),
                    "limit" => t.limit = v.trim_end_matches('%').trim().parse().ok().filter(|x: &u32| *x <= 100),
                    "hours" => {
                        if let Some((a, b)) = v.split_once('-') {
                            let p = |x: &str| x.trim().trim_end_matches(":00").parse::<u32>().ok();
                            if let (Some(a), Some(b)) = (p(a), p(b)) {
                                t.hours = Some((a, b));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        out.push(t);
    }
    out
}

pub fn write_task_file(home: &Path, name: &str, head: &HashMap<String, String>, prompt: &str) -> Option<PathBuf> {
    let dir = home.join("tasks");
    std::fs::create_dir_all(&dir).ok()?;
    let file: String = name.chars().map(|c| if "\\/:*?\"<>|\r\n".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if file.is_empty() {
        return None;
    }
    let mut lines = vec!["---".to_string()];
    for k in ["every", "at", "tools", "model", "hours", "limit", "paused"] {
        if let Some(v) = head.get(k).filter(|v| !v.is_empty()) {
            lines.push(format!("{}: {}", k, v));
        }
    }
    lines.push("---".into());
    lines.push(prompt.trim().to_string());
    lines.push(String::new());
    let path = dir.join(format!("{}.md", file));
    std::fs::write(&path, lines.join("\n")).ok()?;
    Some(path)
}

/// Sets or clears `paused: yes` in a task's file.
pub fn set_task_paused(t: &TaskDef, paused: bool) {
    static RX: OnceLock<Regex> = OnceLock::new();
    static TOP: OnceLock<Regex> = OnceLock::new();
    let Ok(raw) = std::fs::read_to_string(&t.path) else { return };
    let mut raw = RX.get_or_init(|| Regex::new(r"(?m)^\s*paused\s*:.*\r?\n").unwrap()).replace_all(&raw, "").to_string();
    if paused {
        raw = TOP.get_or_init(|| Regex::new(r"^(\s*---\s*\r?\n)").unwrap()).replace(&raw, "${1}paused: yes\n").to_string();
    }
    let _ = std::fs::write(&t.path, raw);
}

pub fn format_when(every: Option<chrono::Duration>, at: Option<&[NaiveTime]>, lang: &str) -> String {
    if let Some(at) = at {
        return tr_fmt(lang, "at {0}", &[&at.iter().map(|t| t.format("%H:%M").to_string()).collect::<Vec<_>>().join(", ")]);
    }
    if let Some(e) = every {
        let m = e.num_minutes();
        return if m % 1440 == 0 {
            tr_fmt(lang, "every {0} d", &[&(m / 1440).to_string()])
        } else if m % 60 == 0 {
            tr_fmt(lang, "every {0} h", &[&(m / 60).to_string()])
        } else {
            tr_fmt(lang, "every {0} min", &[&m.to_string()])
        };
    }
    tr(lang, "no valid \"every\" or \"at\"").to_string()
}

pub fn in_hours(hours: Option<(u32, u32)>, hour: u32) -> bool {
    match hours {
        None => true,
        Some((a, b)) if a <= b => hour >= a && hour < b,
        Some((a, b)) => hour >= a || hour < b, // across midnight: 22-7
    }
}

/// The latest of the task's times that has come: today's, or yesterday's last one.
pub fn task_slot(at: &[NaiveTime], now: NaiveDateTime) -> NaiveDateTime {
    let today = now.date();
    match at.iter().filter(|t| today.and_time(**t) <= now).last() {
        Some(t) => today.and_time(*t),
        None => (today - chrono::Duration::days(1)).and_time(*at.last().unwrap()),
    }
}

/// What a refused call would need as a permission rule in `tools`: a command by its
/// first words, a page by its site, anything else by the tool's name.
pub fn denied_rule(d: &Value) -> Option<String> {
    let tool = d.get("tool_name")?.as_str()?.to_string();
    let input = d.get("tool_input");
    if tool == "PowerShell" || tool == "Bash" {
        let cmd = input.and_then(|i| i.get("command")).and_then(|v| v.as_str())?;
        let mut words = Vec::new();
        for w in cmd.split_whitespace() {
            if words.len() >= 3 || w.starts_with('-') || w.contains(|c: char| "\\/:\"'$|;&<>(){}=".contains(c)) {
                break;
            }
            words.push(w);
        }
        return if words.is_empty() { None } else { Some(format!("{}({}:*)", tool, words.join(" "))) };
    }
    if tool == "WebFetch" {
        let url = input.and_then(|i| i.get("url")).and_then(|v| v.as_str()).unwrap_or("");
        let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
        return Some(if host.is_empty() { "WebFetch".into() } else { format!("WebFetch(domain:{})", host) });
    }
    if ["Write", "Edit", "NotebookEdit"].contains(&tool.as_str()) {
        return None; // tasks never write
    }
    Some(tool)
}

#[derive(Clone, Debug, Default)]
pub struct TaskRunState {
    pub last: Option<NaiveDateTime>,
    pub report: String,
    pub error: String,
    pub asked: String,
    pub history: Vec<(NaiveDateTime, String, bool)>, // at, line, told
}

pub fn load_task_state(path: &Path) -> HashMap<String, TaskRunState> {
    let mut st = HashMap::new();
    let Some(Value::Object(m)) = read_json(path) else { return st };
    for (k, v) in m {
        let s = |key: &str| v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let mut e = TaskRunState { last: v.get("last").and_then(|x| x.as_str()).and_then(parse_ts), report: s("report"), error: s("error"), asked: s("asked"), history: vec![] };
        if e.last.map(|l| l.and_utc().timestamp() < 0).unwrap_or(false) {
            e.last = None; // DateTime.MinValue
        }
        for h in as_list(v.get("history")) {
            let Some(at) = h.get("at").and_then(|x| x.as_str()).and_then(parse_ts) else { continue };
            e.history.push((at, h.get("text").and_then(|x| x.as_str()).unwrap_or("").into(), h.get("told").and_then(|x| x.as_bool()).unwrap_or(true)));
        }
        st.insert(k, e);
    }
    st
}

pub fn save_task_state(path: &Path, st: &HashMap<String, TaskRunState>) {
    let mut o = serde_json::Map::new();
    for (k, e) in st {
        o.insert(
            k.clone(),
            json!({
                "last": e.last.map(|l| ts(&l)).unwrap_or_else(|| "0001-01-01T00:00:00".into()),
                "report": e.report, "error": e.error, "asked": e.asked,
                "history": e.history.iter().map(|(a, t, told)| json!({"at": ts(a), "text": t, "told": told})).collect::<Vec<_>>(),
            }),
        );
    }
    let _ = std::fs::write(path, serde_json::to_string_pretty(&Value::Object(o)).unwrap_or_default());
}

// ---------------------------------------------------------------------- jobs ----

pub struct JobOut {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub timed_out: bool,
}

/// A background process: claude or an approved script, with its output collected.
pub struct Job {
    out: Arc<Mutex<Option<JobOut>>>,
    pid: Arc<AtomicU32>,
}

impl Job {
    pub fn spawn(exe: &Path, args: &[String], cwd: &Path, stdin: Option<String>, timeout: Option<Duration>) -> Job {
        let out = Arc::new(Mutex::new(None));
        let pid = Arc::new(AtomicU32::new(0));
        let (o2, p2, exe, args, cwd) = (Arc::clone(&out), Arc::clone(&pid), exe.to_path_buf(), args.to_vec(), cwd.to_path_buf());
        std::thread::spawn(move || {
            let r = (|| -> Result<JobOut, String> {
                let mut child = Command::new(&exe)
                    .args(&args)
                    .current_dir(&cwd)
                    .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                p2.store(child.id(), Ordering::SeqCst);
                if let (Some(text), Some(mut si)) = (stdin, child.stdin.take()) {
                    std::thread::spawn(move || {
                        let _ = si.write_all(text.as_bytes());
                    });
                }
                let mut so = child.stdout.take().unwrap();
                let mut se = child.stderr.take().unwrap();
                let t_out = std::thread::spawn(move || {
                    let mut b = Vec::new();
                    let _ = so.read_to_end(&mut b);
                    b
                });
                let t_err = std::thread::spawn(move || {
                    let mut b = Vec::new();
                    let _ = se.read_to_end(&mut b);
                    b
                });
                let start = Instant::now();
                let mut timed_out = false;
                let code = loop {
                    if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                        break s.code().unwrap_or(-1);
                    }
                    if timeout.map(|t| start.elapsed() > t).unwrap_or(false) {
                        kill_tree(child.id());
                        timed_out = true;
                        let _ = child.wait();
                        break -1;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                };
                Ok(JobOut {
                    stdout: String::from_utf8_lossy(&t_out.join().unwrap_or_default()).to_string(),
                    stderr: String::from_utf8_lossy(&t_err.join().unwrap_or_default()).to_string(),
                    code,
                    timed_out,
                })
            })();
            let res = r.unwrap_or_else(|e| JobOut { stdout: String::new(), stderr: e, code: -1, timed_out: false });
            if let Ok(mut g) = o2.lock() {
                *g = Some(res);
            }
        });
        Job { out, pid }
    }

    pub fn take(&self) -> Option<JobOut> {
        self.out.lock().ok()?.take()
    }

    pub fn stop(&self) {
        let p = self.pid.load(Ordering::SeqCst);
        if p != 0 {
            kill_tree(p);
        }
    }
}

fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// The `result` object of `claude -p --output-format json`.
pub fn read_result(stdout: &str) -> Option<Value> {
    let t = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    t.lines().rev().find(|l| l.contains("\"type\":\"result\"")).and_then(|l| serde_json::from_str(l).ok())
}

fn failure_text(j: Option<&Value>, o: &JobOut) -> String {
    let mut why = j.and_then(|j| j.get("result")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if why.is_empty() {
        why = o.stderr.trim().to_string();
    }
    if why.is_empty() {
        why = format!("exit {}", o.code);
    }
    cut(&why, 300)
}

// -------------------------------------------------------------------- engine ----

/// What one poll changed, for the main window to act on.
#[derive(Default)]
pub struct EngineEvents {
    pub changed: bool,
    pub notify: Vec<(String, String)>,
    pub wave: bool,
}

pub struct Engine {
    pub chat: ChatState,
    chat_path: PathBuf,
    tasks_state_path: PathBuf,
    prompt_dir: PathBuf,
    chat_job: Option<Job>,
    run_job: Option<(Job, usize)>, // job, message index
    task_job: Option<(Job, TaskDef, bool)>, // job, task, is retry
    task_queue: Vec<String>,
    auto_chain: u32,
    pub tip_ref: Option<String>,
    pub refining: bool,
    claude: Option<PathBuf>,
}

pub struct ContextInputs<'a> {
    pub tips: &'a [crate::advisor::Tip],
    /// The latest of Clawd's own session (the phone, over Remote Control)
    pub remote: &'a [crate::clawd_session::RemoteItem],
}

impl Engine {
    pub fn new(root: &Path, smoke: bool) -> Self {
        let tmp = std::env::temp_dir();
        let (chat_path, tasks_state_path) = if smoke {
            (tmp.join(format!("aiw-chat-{}.json", std::process::id())), tmp.join(format!("aiw-tasks-{}.json", std::process::id())))
        } else {
            (root.join("chat-state.json"), root.join("tasks-state.json"))
        };
        Self {
            chat: load_chat(&chat_path),
            chat_path,
            tasks_state_path,
            prompt_dir: root.to_path_buf(),
            chat_job: None,
            run_job: None,
            task_job: None,
            task_queue: Vec::new(),
            auto_chain: 0,
            tip_ref: None,
            refining: false,
            claude: if smoke { None } else { crate::providers::find_exe_on_path("claude") },
        }
    }

    pub fn busy(&self) -> bool {
        self.chat_job.is_some()
    }
    pub fn running_script(&self) -> bool {
        self.run_job.is_some()
    }
    pub fn running_task(&self) -> Option<&str> {
        self.task_job.as_ref().map(|t| t.1.name.as_str())
    }
    pub fn queued(&self, name: &str) -> bool {
        self.task_queue.iter().any(|n| n == name)
    }
    pub fn task_states(&self) -> HashMap<String, TaskRunState> {
        load_task_state(&self.tasks_state_path)
    }

    fn save(&mut self, home: &Path) {
        save_chat(&self.chat_path, &mut self.chat, home);
    }

    fn add(&mut self, home: &Path, m: ChatMsg) -> usize {
        self.chat.messages.push(m);
        self.save(home);
        // save() may drop the oldest
        self.chat.messages.len() - 1
    }

    pub fn add_note(&mut self, home: &Path, text: &str) {
        self.add(home, ChatMsg::new("note", text));
    }

    /// What Claude gets before each message: time, rights, tips, reminders, lists,
    /// tasks, actions and the recent task reports.
    pub fn context(&self, cfg: &Config, home: &Path, inp: &ContextInputs, job: bool) -> String {
        let n = Local::now();
        let mut lines = vec![
            "<context>".to_string(),
            format!("now: {} (UTC{})", n.format("%Y-%m-%d %H:%M %A"), n.format("%:z")),
        ];
        let admin = unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool();
        lines.push(if !admin {
            "widget elevated: no - you, your run scripts, action commands and tasks have no admin rights: system folders, services, HKLM and the like are refused; if a job needs them, say so".into()
        } else if job {
            "widget elevated: yes - this task runs as administrator too".into()
        } else {
            "widget elevated: yes - your tools and run scripts run as administrator, with no UAC prompt to stop a mistake: be careful with anything that deletes or changes the system".into()
        });
        lines.push(format!("auto-run: {}", if cfg.chat_auto_run { "on - your run scripts start at once, without the user's click" } else { "off" }));
        lines.push(format!("full access: {}", if cfg.chat_bypass { "on - nothing is refused, read files anywhere on the computer" } else { "off" }));
        if inp.tips.is_empty() {
            lines.push("tips: none".into());
        } else {
            lines.push("tips:".into());
            for t in inp.tips {
                lines.push(format!("- {}", t.text));
                if !t.ctx.is_empty() {
                    lines.push(format!("  details: {}", t.ctx));
                }
            }
        }
        let rem_root = home.join("reminders");
        let rem = crate::panel::load_reminders(home, &Default::default());
        if !cfg.show_reminders {
            lines.push("reminders: turned off by the user in Settings - do not set or offer any".into());
        } else if rem.is_empty() {
            lines.push("reminders: none".into());
        } else {
            lines.push("reminders (file in the reminders folder - time - text):".into());
            for r in rem {
                let rel = r.path.strip_prefix(&rem_root).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                let rep = if r.repeat.is_empty() { String::new() } else { format!(" (repeats {})", r.repeat) };
                lines.push(format!("- {} - {}{} - {}", rel, r.at.format("%Y-%m-%d %H:%M"), rep, r.text));
            }
        }
        if !cfg.show_lists {
            lines.push("lists: turned off by the user in Settings - do not keep any".into());
        } else {
            let names = crate::panel::get_list_names(home);
            if !names.is_empty() {
                lines.push("lists (files in the lists folder; \"[x]\" - ticked off):".into());
                for nm in names {
                    let (_, items) = crate::panel::read_list(home, &nm);
                    let its: Vec<String> = items.iter().map(|i| format!("{}{}", if i.done { "[x] " } else { "" }, i.text)).collect();
                    lines.push(format!("- {}: {}", nm, if its.is_empty() { "empty".to_string() } else { its.join("; ") }));
                }
            }
        }
        let tasks = load_tasks(home);
        if !cfg.show_tasks {
            lines.push("recurring tasks: turned off by the user in Settings - they do not run; do not make any".into());
        } else if !tasks.is_empty() {
            let st = self.task_states();
            lines.push("recurring tasks (files in the tasks folder):".into());
            for t in &tasks {
                let last = st.get(&t.name).and_then(|e| e.last).map(|l| l.format("%m-%d %H:%M").to_string()).unwrap_or_else(|| "never".into());
                let when = if t.at.is_some() { format!("at {}", t.at_text) } else { format!("every {}", t.every_text) };
                let tools = if t.tools.is_empty() { String::new() } else { format!(", tools {}", t.tools.join(" ")) };
                let hours = t.hours.map(|(a, b)| format!(", hours {}-{}", a, b)).unwrap_or_default();
                lines.push(format!("- {}: {}{}{}{}, last run {} - {}", t.name, when, tools, hours, if t.paused { ", paused" } else { "" }, last, one_line(&t.prompt)));
            }
        }
        if cfg.show_actions {
            let acts = crate::panel::load_actions(home);
            if !acts.is_empty() {
                lines.push("actions the user saved to run with a click (files in the actions folder; command - run by the widget itself, clawd - sent to you as a message):".into());
                for a in acts {
                    lines.push(format!("- {} ({}): {}", a.name, a.kind, one_line(&a.text)));
                }
            }
        }
        let since = now() - chrono::Duration::hours(24);
        let reports: Vec<&ChatMsg> = self.chat.messages.iter().filter(|m| m.task.is_some() && m.at > since).collect();
        if !reports.is_empty() {
            lines.push("recent reports of your recurring tasks, shown to the user in this chat (the user may be replying to them):".into());
            for m in reports.iter().rev().take(5).rev() {
                lines.push(format!("- {} {}", m.at.format("%m-%d %H:%M"), cut(&one_line(&m.text), 800)));
            }
        }
        if !inp.remote.is_empty() {
            lines.push("recent conversation in your own session (the user on the phone via Remote Control):".into());
            for m in inp.remote.iter().rev().take(12).rev() {
                lines.push(format!("- {} {}: {}", m.at.format("%m-%d %H:%M"), if m.role == "user" { "user" } else { "you" }, cut(&one_line(&m.text), 400)));
            }
        }
        lines.push("</context>".into());
        lines.join("\n")
    }

    /// chat-prompt.md for the current mode: `compact` parts or `full` ones.
    fn chat_prompt_file(&self, cfg: &Config) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.prompt_dir.join("chat-prompt.md")).ok()?;
        let drop = if cfg.chat_compact { "full" } else { "compact" };
        let rx = Regex::new(&format!(r"(?s)<!-- {0} -->.*?<!-- /{0} -->\r?\n", drop)).ok()?;
        let text = rx.replace_all(&text, "");
        let text = Regex::new(r"<!-- /?(compact|full) -->\r?\n").ok()?.replace_all(&text, "").to_string();
        let path = std::env::temp_dir().join(format!("aiw-chat-prompt-{}.md", std::process::id()));
        std::fs::write(&path, text).ok()?;
        Some(path)
    }

    fn tool_rules(cfg: &Config, tools: &[String]) -> Vec<String> {
        let mut rules = Vec::new();
        for t in tools {
            let mcp_server_only = t.starts_with("mcp__") && !t[5..].contains("__");
            if cfg.chat_auto_run || !mcp_server_only {
                rules.push(t.clone());
            } else {
                for v in READ_VERBS {
                    rules.push(format!("{}__{}_*", t, v));
                }
            }
        }
        rules
    }

    /// `hidden`: a message from the widget itself (a script's output, an approval).
    /// `allow`: tools allowed for this one call (actions the user just approved).
    pub fn send(&mut self, text: &str, hidden: bool, allow: &[String], cfg: &Config, home: &Path, inp: &ContextInputs) {
        let text = text.trim();
        if self.chat_job.is_some() || text.is_empty() {
            return;
        }
        let mut text = text.to_string();
        if !hidden {
            // A new word from the user replaces a script or action still waiting
            for m in &mut self.chat.messages {
                if let Some(r) = m.run.as_mut().filter(|r| r.state == "pending") {
                    r.state = "replaced".into();
                }
                if let Some(a) = m.act.as_mut().filter(|a| a.state == "pending") {
                    a.state = "replaced".into();
                }
            }
            self.auto_chain = 0;
            self.add(home, ChatMsg::new("user", &text));
            if let Some(tip) = self.tip_ref.take() {
                text = tr_fmt(&cfg.language, "About the tip \"{0}\": {1}", &[&tip, &text]);
            }
            self.refining = false;
        }
        let Some(exe) = self.claude.clone() else {
            self.add_note(home, &tr_fmt(&cfg.language, "Something went wrong: {0}", &["Claude Code (claude) was not found on PATH"]));
            return;
        };
        // What the user gave the tasks (mail...) the chat may use too
        let mut tools: Vec<String> = load_tasks(home).into_iter().flat_map(|t| t.tools).collect();
        tools.sort();
        tools.dedup();
        let mut ctx = self.context(cfg, home, inp, false);
        if !tools.is_empty() {
            let how = if cfg.chat_auto_run { "all of them at once" } else { "reading at once; actions after the user approves them" };
            ctx = ctx.replace("</context>", &format!("tools you may use besides reading: {} ({})\n</context>", tools.join(" "), how));
        }
        let mut args: Vec<String> = vec![
            "-p".into(), "--output-format".into(), "json".into(), "--model".into(), cfg.chat_model.clone(),
            "--permission-mode".into(), if cfg.chat_bypass { "bypassPermissions".into() } else { "default".into() },
        ];
        if tools.is_empty() {
            args.push("--strict-mcp-config".into());
        }
        args.extend(["--disallowedTools", "Write", "Edit", "NotebookEdit"].map(String::from));
        if let Some(p) = self.chat_prompt_file(cfg) {
            args.push("--append-system-prompt-file".into());
            args.push(p.to_string_lossy().to_string());
        }
        args.push("--allowedTools".into());
        args.extend(READ_ONLY.iter().map(|c| format!("PowerShell({}:*)", c)));
        args.extend(Self::tool_rules(cfg, &tools));
        args.extend(allow.iter().cloned());
        if self.chat.started {
            args.extend(["--resume".to_string(), self.chat.session_id.clone()]);
        } else {
            args.extend(["--session-id".to_string(), self.chat.session_id.clone()]);
        }
        // The chat's own time limit: none for the full agent - the user stops it
        let timeout = if cfg.chat_compact { Some(Duration::from_secs(cfg.chat_timeout_seconds.max(15) as u64)) } else { None };
        self.chat_job = Some(Job::spawn(&exe, &args, home, Some(format!("{}\n\n{}", ctx, text)), timeout));
    }

    pub fn stop_chat(&mut self, home: &Path, lang: &str) {
        if let Some(j) = self.chat_job.take() {
            j.stop();
            self.add_note(home, tr(lang, "Stopped."));
        }
    }

    pub fn reset_chat(&mut self, home: &Path) {
        if self.chat_job.is_some() {
            return;
        }
        self.chat = ChatState { session_id: new_session_id(), started: false, since: Some(now()), messages: Vec::new() };
        self.save(home);
    }

    // ---- approvals

    pub fn start_run(&mut self, idx: usize, home: &Path, lang: &str) {
        if self.run_job.is_some() || self.chat_job.is_some() {
            return;
        }
        let Some(script) = self.chat.messages.get(idx).and_then(|m| m.run.as_ref()).filter(|r| r.state == "pending").map(|r| r.script.clone()) else {
            return;
        };
        // With a BOM: PowerShell 5.1 reads a file without one as ANSI; output in UTF-8
        let ps1 = std::env::temp_dir().join(format!("aiw-run-{}.ps1", std::process::id()));
        let body = format!("\u{feff}[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\r\n{}", script);
        if let Err(e) = std::fs::write(&ps1, body) {
            self.add_note(home, &tr_fmt(lang, "Something went wrong: {0}", &[&e.to_string()]));
            return;
        }
        let args: Vec<String> = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"].iter().map(|s| s.to_string()).chain([ps1.to_string_lossy().to_string()]).collect();
        let job = Job::spawn(Path::new("powershell.exe"), &args, home, None, None);
        if let Some(r) = self.chat.messages[idx].run.as_mut() {
            r.state = "running".into();
        }
        self.run_job = Some((job, idx));
        self.save(home);
    }

    pub fn set_run_state(&mut self, idx: usize, state: &str, home: &Path) {
        if let Some(r) = self.chat.messages.get_mut(idx).and_then(|m| m.run.as_mut()).filter(|r| r.state == "pending") {
            r.state = state.into();
            self.save(home);
        }
    }

    pub fn approve_act(&mut self, idx: usize, cfg: &Config, home: &Path, inp: &ContextInputs) {
        if self.chat_job.is_some() {
            return;
        }
        let Some(a) = self.chat.messages.get_mut(idx).and_then(|m| m.act.as_mut()).filter(|a| a.state == "pending") else { return };
        a.state = "approved".into();
        let calls = a.calls.clone();
        self.save(home);
        let mut tools: Vec<String> = calls.iter().map(|c| c.0.clone()).collect();
        tools.sort();
        tools.dedup();
        let list = calls.iter().map(|(t, i)| format!("- {} {}", t, i)).collect::<Vec<_>>().join("\n");
        self.send(&format!("[approved] The user clicked Run: make exactly these calls now, then say briefly what came of them.\n{}", list), true, &tools, cfg, home, inp);
    }

    pub fn set_act_state(&mut self, idx: usize, state: &str, home: &Path) {
        if let Some(a) = self.chat.messages.get_mut(idx).and_then(|m| m.act.as_mut()).filter(|a| a.state == "pending") {
            a.state = state.into();
            self.save(home);
        }
    }

    /// "Allow" on a task's card: the rules go to the task's `tools`, and it runs again now.
    pub fn grant(&mut self, idx: usize, home: &Path, lang: &str) {
        let Some(g) = self.chat.messages.get(idx).and_then(|m| m.grant.clone()).filter(|g| g.state == "pending") else { return };
        let Some(t) = load_tasks(home).into_iter().find(|t| t.name == g.task) else {
            self.chat.messages[idx].grant.as_mut().unwrap().state = "gone".into();
            self.save(home);
            return;
        };
        let mut all = t.tools.clone();
        all.extend(g.rules.iter().filter(|r| !t.tools.contains(r)).cloned());
        let line = format!("tools: {}", all.join(" "));
        let res = std::fs::read_to_string(&t.path).map(|raw| {
            let rx = Regex::new(r"(?m)^\s*tools\s*:.*$").unwrap();
            if rx.is_match(&raw) {
                rx.replace(&raw, regex::NoExpand(&line)).to_string()
            } else {
                Regex::new(r"^(\s*---\s*\r?\n)").unwrap().replace(&raw, |c: &regex::Captures| format!("{}{}\n", &c[1], line)).to_string()
            }
        });
        match res.and_then(|raw| std::fs::write(&t.path, raw)) {
            Ok(_) => {
                self.chat.messages[idx].grant.as_mut().unwrap().state = "granted".into();
                self.save(home);
                let mut st = self.task_states();
                if let Some(e) = st.get_mut(&t.name) {
                    e.last = None;
                    e.asked.clear();
                    save_task_state(&self.tasks_state_path, &st);
                }
            }
            Err(e) => self.add_note(home, &tr_fmt(lang, "Something went wrong: {0}", &[&e.to_string()])),
        }
    }

    pub fn set_grant_state(&mut self, idx: usize, state: &str, home: &Path) {
        if let Some(g) = self.chat.messages.get_mut(idx).and_then(|m| m.grant.as_mut()).filter(|g| g.state == "pending") {
            g.state = state.into();
            self.save(home);
        }
    }

    // ---- tasks

    /// "Run now": at once if nothing runs, otherwise after the running one.
    pub fn request_task_run(&mut self, name: &str) {
        if self.running_task() != Some(name) && !self.queued(name) {
            self.task_queue.push(name.to_string());
        }
    }

    fn start_task(&mut self, t: TaskDef, model: Option<String>, retry: bool, cfg: &Config, home: &Path, inp: &ContextInputs) {
        if self.task_job.is_some() || t.prompt.is_empty() {
            return;
        }
        let Some(exe) = self.claude.clone() else {
            self.task_result(&t, None, "Claude Code (claude) was not found on PATH", vec![], "", cfg, home, &mut EngineEvents::default());
            return;
        };
        let st = self.task_states();
        let prev = st.get(&t.name);
        let when = if t.at.is_some() { format!("at=\"{}\"", t.at_text) } else { format!("every=\"{}\"", t.every_text) };
        let mut head = vec![format!("<task name=\"{}\" {}>", t.name, when)];
        let zone = Local::now().format("%:z").to_string();
        match prev.and_then(|p| p.last) {
            Some(l) => {
                let utc = Local.from_local_datetime(&l).earliest().map(|d| d.naive_utc().format("%Y-%m-%dT%H:%MZ").to_string()).unwrap_or_default();
                head.push(format!("last run: {} local time (UTC{}) = {}", l.format("%Y-%m-%d %H:%M"), zone, utc));
            }
            None => head.push("last run: never - this is the first one".into()),
        }
        if let Some(p) = prev {
            let runs: Vec<_> = p.history.iter().rev().take(5).rev().collect();
            if !runs.is_empty() {
                head.push("recent runs, oldest first (\"told\" - the user was told):".into());
                for (at, text, told) in runs {
                    head.push(format!("- {}{}: {}", at.format("%m-%d %H:%M"), if *told { " told" } else { "" }, text));
                }
            }
            if !p.report.is_empty() {
                head.push(format!("your last message to the user:\n{}", p.report));
            }
        }
        head.push("</task>".into());
        let text = format!(
            "{}\n\n{}\n\n{}\n\n(Answer in the fields: tell = false unless the user needs to know or do something now; message - only when tell is true; summary - always, one short line.)",
            self.context(cfg, home, inp, true),
            head.join("\n"),
            t.prompt
        );
        let model = model.unwrap_or_else(|| if t.model.is_empty() { cfg.quick_model.clone() } else { t.model.clone() });
        let mut args: Vec<String> = vec![
            "-p".into(), "--output-format".into(), "json".into(), "--model".into(), model,
            "--json-schema".into(), TASK_SCHEMA.into(), "--permission-mode".into(), "default".into(),
            "--no-session-persistence".into(), "--disallowedTools".into(), "Write".into(), "Edit".into(), "NotebookEdit".into(),
        ];
        let prompt = self.prompt_dir.join("tasks-prompt.md");
        if prompt.exists() {
            args.push("--append-system-prompt-file".into());
            args.push(prompt.to_string_lossy().to_string());
        }
        args.push("--allowedTools".into());
        args.extend(READ_ONLY.iter().map(|c| format!("PowerShell({}:*)", c)));
        args.extend(t.tools.iter().cloned());
        let timeout = Duration::from_secs(cfg.chat_timeout_seconds.max(30) as u64);
        let job = Job::spawn(&exe, &args, home, Some(text), Some(timeout));
        self.task_job = Some((job, t, retry));
    }

    /// What came of a run: `report` - the message for the user ("" - nothing to tell,
    /// None on failure), `why` - what went wrong, `summary` - the line for the history.
    #[allow(clippy::too_many_arguments)]
    fn task_result(&mut self, t: &TaskDef, report: Option<&str>, why: &str, need: Vec<String>, summary: &str, cfg: &Config, home: &Path, ev: &mut EngineEvents) {
        let lang = cfg.language.as_str();
        let mut st = self.task_states();
        let e = st.entry(t.name.clone()).or_default();
        e.last = Some(now());
        let Some(report) = report else {
            // The same failure every ten minutes is said once
            if why != e.error {
                let note = tr_fmt(lang, "Task \"{0}\" failed: {1}", &[&t.name, why]);
                e.error = why.to_string();
                save_task_state(&self.tasks_state_path, &st);
                self.add_note(home, &note);
            } else {
                save_task_state(&self.tasks_state_path, &st);
            }
            ev.changed = true;
            return;
        };
        e.error.clear();
        static NOTHING: OnceLock<Regex> = OnceLock::new();
        static NOTHING_END: OnceLock<Regex> = OnceLock::new();
        let nothing = NOTHING.get_or_init(|| Regex::new(r"^\W*NOTHING\W*$").unwrap());
        let said = report.trim().to_string();
        let summary = cut(&one_line(summary), 200);
        let told = !said.is_empty() && !nothing.is_match(&said);
        if !summary.is_empty() || told {
            let line = if summary.is_empty() { cut(&one_line(&said), 200) } else { summary };
            e.history.push((now(), line, told));
            while e.history.len() > TASK_HISTORY_KEEP {
                e.history.remove(0);
            }
        }
        // Refused permissions: a card to allow them, asked once for the same set
        let mut need: Vec<String> = need.into_iter().filter(|r| !t.tools.contains(r)).collect();
        need.sort();
        need.dedup();
        let ask_key = need.join(" ");
        if !need.is_empty() && ask_key != e.asked {
            e.asked = ask_key;
            save_task_state(&self.tasks_state_path, &st);
            let body = if told { said.clone() } else { tr(lang, "The task needs permissions it can't ask for in the background.").to_string() };
            let mut m = ChatMsg::new("clawd", &format!("[{}] {}", t.name, body));
            m.task = Some(t.name.clone());
            m.grant = Some(GrantBlock { task: t.name.clone(), rules: need, state: "pending".into() });
            self.add(home, m);
            ev.notify.push((format!("Clawd · {}", t.name), tr(lang, "The task needs permissions it can't ask for in the background.").into()));
            ev.changed = true;
            return;
        }
        let quiet_end = NOTHING_END.get_or_init(|| Regex::new(r"(?:^|\n)\W*NOTHING\W*$").unwrap());
        if !told || (quiet_end.is_match(&said) && !said.contains("```")) {
            save_task_state(&self.tasks_state_path, &st);
            return;
        }
        let (text, run, ops, mut notes) = parse_reply(&said, cfg);
        notes.extend(apply_ops(ops, home, lang));
        e.report = cut(&text, 1500);
        save_task_state(&self.tasks_state_path, &st);
        let mut m = ChatMsg::new("clawd", &format!("[{}] {}", t.name, text));
        m.task = Some(t.name.clone());
        m.run = run.map(|s| RunBlock { script: s, state: "pending".into(), code: None });
        self.add(home, m);
        for n in notes {
            self.add_note(home, &n);
        }
        ev.notify.push((format!("Clawd · {}", t.name), cut(&text, 200)));
        ev.wave = true;
        ev.changed = true;
    }

    /// Usage that makes tasks wait (the higher of the session and the week), if any.
    pub fn budget_wait(t: &TaskDef, cfg: &Config, usage_pct: Option<u32>) -> Option<u32> {
        let max = t.limit.unwrap_or(cfg.tasks_max_percent as u32);
        if max == 0 || max >= 100 {
            return None;
        }
        usage_pct.filter(|p| *p >= max)
    }

    // ---- the tick

    /// Picks up finished jobs and starts due tasks. Cheap when nothing is running.
    pub fn poll(&mut self, cfg: &Config, home: &Path, inp: &ContextInputs, usage_pct: Option<u32>, run_tasks: bool) -> EngineEvents {
        let mut ev = EngineEvents::default();
        let lang = cfg.language.clone();

        // An approved script finished: Claude sums up what happened
        if let Some(o) = self.run_job.as_ref().and_then(|(j, _)| j.take()) {
            let (_, idx) = self.run_job.take().unwrap();
            if let Some(r) = self.chat.messages.get_mut(idx).and_then(|m| m.run.as_mut()) {
                r.state = "done".into();
                r.code = Some(o.code);
            }
            self.save(home);
            let mut text = format!("{}{}", o.stdout, o.stderr).trim().to_string();
            if text.chars().count() > 3000 {
                let skip = text.chars().count() - 3000;
                text = format!("…{}", text.chars().skip(skip).collect::<String>());
            }
            self.send(&format!("[run result] exit code {}\n{}", o.code, text), true, &[], cfg, home, inp);
            ev.changed = true;
        }

        // A chat reply
        if let Some(o) = self.chat_job.as_ref().and_then(|j| j.take()) {
            self.chat_job = None;
            let j = read_result(&o.stdout);
            let ok = j.as_ref().map(|j| !j.get("is_error").and_then(|v| v.as_bool()).unwrap_or(false) && j.get("result").map(|r| !r.is_null()).unwrap_or(false)).unwrap_or(false);
            if o.timed_out {
                self.add_note(home, &tr_fmt(&lang, "No answer in {0} s - cancelled. Try asking more narrowly.", &[&cfg.chat_timeout_seconds.to_string()]));
            } else if ok {
                let j = j.unwrap();
                self.chat.started = true;
                let reply = j.get("result").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let (text, run, ops, mut notes) = parse_reply(&reply, cfg);
                notes.extend(apply_ops(ops, home, &lang));
                // MCP actions Claude Code refused for want of permission: a card to approve
                let calls: Vec<(String, String)> = as_list(j.get("permission_denials"))
                    .iter()
                    .filter_map(|d| {
                        let tool = d.get("tool_name")?.as_str()?;
                        tool.starts_with("mcp__").then(|| (tool.to_string(), d.get("tool_input").map(|v| v.to_string()).unwrap_or_default()))
                    })
                    .collect();
                let mut idx = None;
                if !text.is_empty() || run.is_some() || !calls.is_empty() {
                    let mut m = ChatMsg::new("clawd", &text);
                    m.run = run.map(|s| RunBlock { script: s, state: "pending".into(), code: None });
                    if !calls.is_empty() {
                        m.act = Some(ActBlock { state: "pending".into(), calls });
                    }
                    idx = Some(self.add(home, m));
                }
                for n in notes {
                    self.add_note(home, &n);
                }
                // Auto mode: a few scripts in a row run without a click
                if let Some(i) = idx.filter(|i| self.chat.messages[*i].run.is_some()) {
                    if cfg.chat_auto_run {
                        if self.auto_chain < AUTO_CHAIN_MAX {
                            self.auto_chain += 1;
                            self.start_run(i, home, &lang);
                        } else {
                            self.add_note(home, &tr_fmt(&lang, "{0} scripts in a row ran by themselves - this one waits for a click", &[&AUTO_CHAIN_MAX.to_string()]));
                        }
                    }
                }
            } else {
                self.add_note(home, &tr_fmt(&lang, "Something went wrong: {0}", &[&failure_text(j.as_ref(), &o)]));
            }
            ev.wave = true;
            ev.changed = true;
        }

        // A task run
        if let Some(o) = self.task_job.as_ref().and_then(|(j, _, _)| j.take()) {
            let (_, t, retry) = self.task_job.take().unwrap();
            let j = read_result(&o.stdout);
            let ok = j.as_ref().map(|j| !j.get("is_error").and_then(|v| v.as_bool()).unwrap_or(false) && j.get("result").map(|r| !r.is_null()).unwrap_or(false)).unwrap_or(false);
            if o.timed_out {
                let why = tr_fmt(&lang, "no answer in {0} s", &[&cfg.chat_timeout_seconds.to_string()]);
                self.task_result(&t, None, &why, vec![], "", cfg, home, &mut ev);
            } else if ok {
                let j = j.unwrap();
                let need: Vec<String> = as_list(j.get("permission_denials")).iter().filter_map(denied_rule).collect();
                if let Some(so) = j.get("structured_output").filter(|v| v.is_object()) {
                    let tell = so.get("tell").and_then(|v| v.as_bool()).unwrap_or(false);
                    let msg = if tell { so.get("message").and_then(|v| v.as_str()).unwrap_or("") } else { "" };
                    let summary = so.get("summary").and_then(|v| v.as_str()).unwrap_or("");
                    self.task_result(&t, Some(msg), "", need, summary, cfg, home, &mut ev);
                } else {
                    let result = j.get("result").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                    if result.is_empty() && need.is_empty() {
                        // A small model now and then stops without a word: one more go with the chat's model
                        if !retry {
                            self.start_task(t.clone(), Some(cfg.chat_model.clone()), true, cfg, home, inp);
                        }
                        if self.task_job.is_none() {
                            self.task_result(&t, None, tr(&lang, "the model stopped without an answer"), vec![], "", cfg, home, &mut ev);
                        }
                    } else {
                        self.task_result(&t, Some(&result), "", need, "", cfg, home, &mut ev);
                    }
                }
            } else {
                let why = failure_text(j.as_ref(), &o);
                self.task_result(&t, None, &why, vec![], "", cfg, home, &mut ev);
            }
            ev.changed = true;
        }

        // Next task: asked by hand first, then whatever is due
        if run_tasks && cfg.show_tasks && self.task_job.is_none() {
            let tasks = load_tasks(home);
            while !self.task_queue.is_empty() && self.task_job.is_none() {
                let name = self.task_queue.remove(0);
                if let Some(t) = tasks.iter().find(|t| t.name == name).cloned() {
                    self.start_task(t, None, false, cfg, home, inp);
                    ev.changed = true;
                }
            }
            if self.task_job.is_none() {
                if let Some(t) = self.due_task(&tasks, cfg, usage_pct) {
                    self.start_task(t, None, false, cfg, home, inp);
                    ev.changed = true;
                }
            }
        }
        ev
    }

    fn due_task(&self, tasks: &[TaskDef], cfg: &Config, usage_pct: Option<u32>) -> Option<TaskDef> {
        let st = self.task_states();
        let now = now();
        for t in tasks {
            if t.paused || (t.at.is_none() && t.every.is_none()) || Self::budget_wait(t, cfg, usage_pct).is_some() {
                continue;
            }
            let last = st.get(&t.name).and_then(|e| e.last);
            if let Some(at) = &t.at {
                // Once per time of day; a time missed while the PC was off - once, when it is on.
                // A new task waits for its next time instead of going off for yesterday's.
                let made = std::fs::metadata(&t.path).and_then(|m| m.created()).ok().map(|c| chrono::DateTime::<Local>::from(c).naive_local());
                let since = match (last, made) {
                    (Some(l), Some(m)) => Some(l.max(m)),
                    (l, m) => l.or(m),
                };
                if since.map(|s| task_slot(at, now) > s).unwrap_or(true) {
                    return Some(t.clone());
                }
                continue;
            }
            if !in_hours(t.hours, now.time().format("%H").to_string().parse().unwrap_or(0)) {
                continue;
            }
            if last.map(|l| now - l >= t.every.unwrap()).unwrap_or(true) {
                return Some(t.clone());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    #[test]
    fn reply_blocks() {
        let reply = "Done.\n\n```run\nGet-Date\n```\n\n```remind\n2030-01-02T10:00 weekly | call **Alex**\n```\n```list-add\nShopping | milk\n```\n```task\nname: Mail\nevery: 10m\ntools: mcp__mail\n---\nCheck the inbox.\n```";
        let (text, run, ops, notes) = parse_reply(reply, &cfg());
        assert_eq!(text, "Done.");
        assert_eq!(run.as_deref(), Some("Get-Date"));
        assert!(notes.is_empty());
        assert_eq!(ops.len(), 3);
        assert!(matches!(&ops[0], BlockOp::Remind(at, rep, t) if at.format("%Y-%m-%d %H:%M").to_string() == "2030-01-02 10:00" && rep == "weekly" && t == "call **Alex**"));
        assert!(matches!(&ops[2], BlockOp::Task(n, h, body) if n == "Mail" && h["tools"] == "mcp__mail" && body == "Check the inbox."));
        let mut off = cfg();
        off.show_lists = false;
        let (_, _, ops, notes) = parse_reply(reply, &off);
        assert_eq!(ops.len(), 2);
        assert_eq!(notes, vec!["Turned off in Settings, skipped: Lists".to_string()]);
        assert_eq!(plain_text("a **b** `c`\n\n\n\nd"), "a b c\n\nd");
    }

    #[test]
    fn apply_to_files() {
        let home = std::env::temp_dir().join(format!("aiw-clawd-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let reply = "```list-add\nshopping | Milk\n```\n```task\nname: Mail\nevery: 10m\n---\nCheck it.\n```\n```remind\n2030-01-02T10:00 | Dentist\n```";
        let (_, _, ops, _) = parse_reply(reply, &cfg());
        let notes = apply_ops(ops, &home, "en");
        assert_eq!(notes.len(), 3, "{:?}", notes);
        assert!(notes[1].starts_with("Task \"Mail\": every 10 min"));
        let (_, items) = crate::panel::read_list(&home, "Shopping");
        assert_eq!(items.len(), 1);
        let (_, _, ops, _) = parse_reply("```list-check\nShopping | milk\n```\n```remind-cancel\nDentist\n```\n```task-remove\nMail\n```", &cfg());
        let notes = apply_ops(ops, &home, "en");
        assert_eq!(notes, vec!["Shopping: ticked milk", "Reminder cancelled: Dentist", "Task removed: Mail"]);
        assert!(crate::panel::read_list(&home, "Shopping").1[0].done);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn schedules() {
        assert_eq!(read_task_every("10m").map(|d| d.num_minutes()), Some(10));
        assert_eq!(read_task_every("1m").map(|d| d.num_minutes()), Some(2));
        assert_eq!(read_task_every("2 horas").map(|d| d.num_minutes()), Some(120));
        assert_eq!(read_task_schedule("every 2 hours 8-23"), Some(("2h".into(), "".into(), "8-23".into())));
        assert_eq!(read_task_schedule("каждый час"), Some(("1h".into(), "".into(), "".into())));
        assert_eq!(read_task_schedule("todo dia"), Some(("1d".into(), "".into(), "".into())));
        assert_eq!(read_task_schedule("18:00, 9"), Some(("".into(), "09:00, 18:00".into(), "".into())));
        assert_eq!(read_task_schedule("sometimes"), None);
        assert_eq!(split_task_tools("mcp__mail, PowerShell(gh issue list:*) WebFetch(domain:github.com)"), vec!["mcp__mail", "PowerShell(gh issue list:*)", "WebFetch(domain:github.com)"]);
        assert!(in_hours(Some((22, 7)), 23) && in_hours(Some((22, 7)), 3) && !in_hours(Some((22, 7)), 12) && !in_hours(Some((8, 23)), 23));
        let at = read_task_at("09:00, 18:00").unwrap();
        let d = |s: &str| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        assert_eq!(task_slot(&at, d("2026-12-02 12:00")), d("2026-12-02 09:00"));
        assert_eq!(task_slot(&at, d("2026-12-02 08:00")), d("2026-12-01 18:00"));
        assert_eq!(denied_rule(&json!({"tool_name": "PowerShell", "tool_input": {"command": "gh issue list --repo x"}})).as_deref(), Some("PowerShell(gh issue list:*)"));
        assert_eq!(denied_rule(&json!({"tool_name": "WebFetch", "tool_input": {"url": "https://github.com/a/b"}})).as_deref(), Some("WebFetch(domain:github.com)"));
        assert_eq!(denied_rule(&json!({"tool_name": "Write", "tool_input": {}})), None);
    }

    #[test]
    fn state_files_round_trip() {
        let dir = std::env::temp_dir().join(format!("aiw-clawd-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("chat-state.json");
        // The PowerShell edition's format: BOM, one message written without an array
        std::fs::write(&p, "\u{feff}{\"sessionId\":\"abc\",\"started\":true,\"since\":\"0001-01-01T00:00:00\",\"messages\":{\"role\":\"clawd\",\"text\":\"hi\",\"at\":\"2026-12-02T10:00:00\",\"run\":{\"script\":\"Get-Date\",\"state\":\"running\",\"code\":null}}}").unwrap();
        let mut c = load_chat(&p);
        assert_eq!((c.session_id.as_str(), c.started, c.messages.len()), ("abc", true, 1));
        assert_eq!(c.messages[0].run.as_ref().unwrap().state, "done");
        c.messages.push(ChatMsg::new("user", "yo"));
        save_chat(&p, &mut c, &dir);
        let back = load_chat(&p);
        assert_eq!(back.messages.len(), 2);
        assert!(dir.join("chat-log.md").exists());
        let tp = dir.join("tasks-state.json");
        let mut st = HashMap::new();
        st.insert("Mail".to_string(), TaskRunState { last: Some(now()), history: vec![(now(), "2 new".into(), true)], ..Default::default() });
        save_task_state(&tp, &st);
        let b = load_task_state(&tp);
        assert_eq!(b["Mail"].history.len(), 1);
        assert!(b["Mail"].last.is_some());
        std::fs::write(&tp, "{\"Mail\":{\"last\":\"0001-01-01T00:00:00\",\"report\":\"\",\"error\":\"\",\"history\":null}}").unwrap();
        assert!(load_task_state(&tp)["Mail"].last.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
