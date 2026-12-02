// Optional (clawdSession): Clawd's own interactive Claude Code session in his home
// folder, with Remote Control under the widget's name (clawdSessionName), to talk to
// him from the phone or claude.ai. The widget keeps it running: started with the widget,
// started again if it is gone, back in its own conversation (--resume with the id
// remembered in clawd-state.json). Its conversation is also read back into the panel's
// chat (the phone feed). Port of lib/clawd-session.ps1 and the phone feed of lib/chat.ps1
// from clawd-usage-winwidget (MIT). clawd-state.json is shared with the PowerShell edition.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::os::windows::process::CommandExt;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDateTime};
use serde_json::Value;

use crate::config::{user_home_dir, Config};
use crate::providers::SessionInfo;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REMOTE_KEEP: usize = 40;

pub fn session_name(cfg: &Config) -> String {
    let n = cfg.clawd_session_name.trim();
    if n.is_empty() { "ai-usage-widget".into() } else { n.to_string() }
}

fn claude_dir() -> PathBuf {
    crate::claude_settings::claude_config_dir()
}

/// Claude Code's global settings, where trusted folders are kept.
fn global_config_path() -> PathBuf {
    match std::env::var("CLAUDE_CONFIG_DIR") {
        Ok(d) if !d.trim().is_empty() => PathBuf::from(d.trim()).join(".claude.json"),
        _ => user_home_dir().join(".claude.json"),
    }
}

/// Conversations live in projects\<folder with every non-alphanumeric as -> in Claude Code's folder.
pub fn transcript_path(home: &Path, id: &str) -> PathBuf {
    let key: String = home.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    claude_dir().join("projects").join(key).join(format!("{}.jsonl", id))
}

/// In a folder not trusted yet Claude Code asks about it in the terminal: a hidden
/// window would wait for that answer forever.
pub fn folder_trusted(dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(global_config_path()) else { return false };
    let Ok(j) = serde_json::from_str::<Value>(&raw) else { return false };
    let want = dir.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    j.get("projects")
        .and_then(|p| p.as_object())
        .map(|m| {
            m.iter().any(|(k, v)| {
                k.replace('/', "\\").trim_end_matches('\\').to_lowercase() == want
                    && v.get("hasTrustDialogAccepted").and_then(|x| x.as_bool()).unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// Base64 of a PowerShell command in UTF-16LE, for -EncodedCommand.
pub fn encode_ps(cmd: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = cmd.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::new();
    for ch in bytes.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// True when the conversation says Remote Control was lost after the session started.
pub fn rc_lost(transcript: &Path, started_ms: i64) -> bool {
    let Ok(mut f) = std::fs::File::open(transcript) else { return false };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let n = len.min(262_144);
    if f.seek(SeekFrom::Start(len - n)).is_err() {
        return false;
    }
    let mut buf = Vec::with_capacity(n as usize);
    if f.take(n).read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines() {
        if !line.contains("\"content\":\"Remote Control disconnected") {
            continue;
        }
        if let Some(ts) = line.split("\"timestamp\":\"").nth(1).and_then(|r| r.split('"').next()) {
            if let Ok(t) = DateTime::parse_from_rfc3339(ts) {
                if t.timestamp_millis() >= started_ms {
                    return true;
                }
            }
        }
    }
    false
}

pub struct ClawdSessionKeeper {
    state_path: PathBuf,
    prompt_path: PathBuf,
    launched: Option<Instant>,
    misses: u32,
    /// Remote Control lost while the session runs: 1 - fork the conversation next start,
    /// 2 - a fresh one, 3 - give up until restart
    rc_retry: u32,
    pub last_error: String,
    /// The name the running session was started with: a new one in Settings restarts it
    started_name: String,
}

impl ClawdSessionKeeper {
    pub fn new(root: &Path) -> Self {
        Self {
            state_path: root.join("clawd-state.json"),
            prompt_path: root.join("clawd-session-prompt.md"),
            launched: None,
            misses: 0,
            rc_retry: 0,
            last_error: String::new(),
            started_name: String::new(),
        }
    }

    pub fn session_id(&self) -> String {
        std::fs::read_to_string(&self.state_path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
            .and_then(|j| j.get("sessionId").and_then(|v| v.as_str()).map(String::from))
            .unwrap_or_default()
    }

    fn set_session_id(&self, id: &str) {
        if id != self.session_id() {
            let _ = std::fs::write(&self.state_path, serde_json::json!({ "sessionId": id }).to_string());
        }
    }

    /// The `claude` arguments for a start.
    pub fn claude_args(&self, cfg: &Config, home: &Path) -> Vec<String> {
        let name = session_name(cfg);
        let mut a = vec!["-n".to_string(), name.clone()];
        let id = self.session_id();
        if !id.is_empty() && self.rc_retry < 2 && transcript_path(home, &id).exists() {
            a.push("--resume".into());
            a.push(id);
            if self.rc_retry == 1 {
                a.push("--fork-session".into());
            }
        }
        a.push("--remote-control".into());
        a.push(name);
        if self.prompt_path.exists() {
            a.push("--append-system-prompt-file".into());
            a.push(self.prompt_path.to_string_lossy().to_string());
        }
        a
    }

    fn start(&mut self, cfg: &Config, home: &Path, claude: &Path) -> Result<(), String> {
        let args: Vec<String> = self.claude_args(cfg, home).iter().map(|a| ps_quote(a)).collect();
        let hidden = cfg.clawd_session_hidden && folder_trusted(home);
        let mut cmd = format!("Set-Location -LiteralPath {}; & {} {}", ps_quote(&home.to_string_lossy()), ps_quote(&claude.to_string_lossy()), args.join(" "));
        if !hidden {
            // A visible window stays open with the exit code, so a failed start can be read
            cmd += "; Write-Host \"claude exited with code $LASTEXITCODE\"";
        }
        let enc = encode_ps(&cmd);
        let (exe, argv): (String, Vec<String>) = if hidden {
            ("powershell.exe".into(), vec!["-NoProfile".into(), "-WindowStyle".into(), "Hidden".into(), "-EncodedCommand".into(), enc])
        } else if let Some(wt) = crate::providers::find_exe_on_path("wt") {
            (wt.to_string_lossy().to_string(), vec!["new-tab".into(), "powershell.exe".into(), "-NoExit".into(), "-EncodedCommand".into(), enc])
        } else {
            ("powershell.exe".into(), vec!["-NoExit".into(), "-EncodedCommand".into(), enc])
        };
        let admin = unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool();
        if cfg.clawd_session_admin && !admin {
            // Elevation waits on the UAC prompt: leave that to a hidden helper
            let outer = format!(
                "Start-Process -FilePath {} -Verb RunAs -WindowStyle {} -ArgumentList {}",
                ps_quote(&exe),
                if hidden { "Hidden" } else { "Normal" },
                argv.iter().map(|a| ps_quote(a)).collect::<Vec<_>>().join(",")
            );
            Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-EncodedCommand", &encode_ps(&outer)])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            let mut c = Command::new(&exe);
            c.args(&argv).stdin(Stdio::null());
            if hidden {
                c.creation_flags(CREATE_NO_WINDOW);
            }
            c.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
    }

    /// Every refresh: a session in the home folder - remember Clawd's id; none - start one.
    pub fn tick(&mut self, cfg: &Config, home: &Path, sessions: &[SessionInfo]) {
        if !cfg.clawd_session {
            return;
        }
        let name = session_name(cfg);
        if !self.started_name.is_empty() && self.started_name != name {
            // Renamed in Settings: stop the old one, a session with the new name starts below
            let old = std::mem::replace(&mut self.started_name, name.clone());
            for s in sessions {
                if s.name == old && same_dir(&s.cwd, home) && s.pid != 0 {
                    kill_tree(s.pid);
                }
            }
            self.launched = None;
            self.misses = 0;
            return;
        }
        self.started_name = name;
        let there: Vec<&SessionInfo> = sessions.iter().filter(|s| s.host.is_empty() && same_dir(&s.cwd, home) && s.kind == "interactive").collect();
        if !there.is_empty() {
            self.misses = 0;
            let name = session_name(cfg);
            let Some(mine) = there.iter().find(|s| s.name == name && !s.session_id.is_empty()) else { return };
            if self.rc_retry < 3 && rc_lost(&transcript_path(home, &mine.session_id), mine.started_ms) {
                // Alive but unreachable from the phone: stop it, the next tick starts another
                self.rc_retry += 1;
                crate::log::write_widget_log("clawd session", if self.rc_retry >= 3 { "Remote Control lost, giving up until restart" } else { "Remote Control lost, restarting" });
                if self.rc_retry < 3 {
                    kill_tree(mine.pid);
                    self.launched = None;
                }
                return;
            }
            self.set_session_id(&mine.session_id);
            return;
        }
        // Just started: give it time to show up in the registry
        if self.launched.map(|l| l.elapsed() < Duration::from_secs(180)).unwrap_or(false) {
            return;
        }
        // Three starts in a row with nothing to show for it: stop trying until restart
        if self.misses >= 3 {
            return;
        }
        if self.launched.is_some() {
            self.misses += 1;
            if self.misses >= 3 {
                crate::log::write_widget_log("clawd session", "did not start three times, giving up until restart");
                return;
            }
        }
        let Some(claude) = crate::providers::find_exe_on_path("claude") else {
            self.last_error = "Claude Code (claude) was not found on PATH".into();
            return;
        };
        self.launched = Some(Instant::now());
        if let Err(e) = self.start(cfg, home, &claude) {
            self.last_error = e.clone();
            crate::log::write_widget_log("clawd session", &e);
        }
    }
}

fn same_dir(cwd: &str, home: &Path) -> bool {
    !cwd.is_empty() && cwd.trim_end_matches('\\').eq_ignore_ascii_case(home.to_string_lossy().trim_end_matches('\\'))
}

fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

// ----------------------------------------------------------- the phone feed ----

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteItem {
    pub role: String, // user | clawd
    pub text: String,
    pub at: NaiveDateTime,
}

/// The conversation of Clawd's own session, read as it grows (only what was added since
/// the last look; the file holds tool output too).
#[derive(Default)]
pub struct PhoneFeed {
    path: PathBuf,
    offset: u64,
    pub items: Vec<RemoteItem>,
}

impl PhoneFeed {
    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn update(&mut self, path: &Path, since: Option<NaiveDateTime>) -> bool {
        if path != self.path {
            self.path = path.to_path_buf();
            self.offset = 0;
            self.items.clear();
        }
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
            self.items.clear();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut buf = Vec::new();
        if f.take(len - self.offset).read_to_end(&mut buf).is_err() {
            return false;
        }
        // Only whole lines: the last one may still be being written
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return false };
        self.offset += end as u64 + 1;
        let before = self.items.len();
        for line in String::from_utf8_lossy(&buf[..end]).lines() {
            if let Some(it) = parse_feed_line(line) {
                if it.role == "clawd" {
                    if let Some(last) = self.items.last_mut().filter(|l| l.role == "clawd") {
                        // Several text pieces between tool calls make one reply
                        last.text = format!("{}\n\n{}", last.text, it.text);
                        continue;
                    }
                }
                if since.map(|s| it.at < s).unwrap_or(false) {
                    continue;
                }
                self.items.push(it);
            }
        }
        if self.items.len() > REMOTE_KEEP {
            let drop = self.items.len() - REMOTE_KEEP;
            self.items.drain(..drop);
        }
        self.items.len() != before || end > 0
    }
}

pub fn parse_feed_line(line: &str) -> Option<RemoteItem> {
    // Cheap filters first: most lines are tool calls and their output
    if !(line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")) || line.contains("\"tool_result\"") || line.contains("\"isMeta\":true") {
        return None;
    }
    let j: Value = serde_json::from_str(line).ok()?;
    let ty = j.get("type")?.as_str()?;
    if !(ty == "user" || ty == "assistant") || j.get("isSidechain").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    let c = j.get("message")?.get("content")?;
    let say = match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|x| x.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|x| x.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => return None,
    };
    let say = crate::clawd::plain_text(&say);
    // Commands, caveats and reminders injected by Claude Code are not words
    if say.is_empty() || say.starts_with('<') {
        return None;
    }
    let at = j
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Local).naive_local())
        .unwrap_or_default();
    Some(RemoteItem { role: if ty == "user" { "user".into() } else { "clawd".into() }, text: say, at })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_for_powershell() {
        // [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('dir'))
        assert_eq!(encode_ps("dir"), "ZABpAHIA");
        assert_eq!(ps_quote("it's"), "'it''s'");
    }

    #[test]
    fn feed_lines() {
        let u = r#"{"type":"user","message":{"role":"user","content":"hi **there**"},"timestamp":"2026-12-02T10:00:00Z"}"#;
        let a = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","name":"x"}]},"timestamp":"2026-12-02T10:00:05Z"}"#;
        let tool = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"..."}]}}"#;
        let meta = r#"{"type":"user","isMeta":true,"message":{"content":"<command-name>"}}"#;
        assert_eq!(parse_feed_line(u).map(|i| (i.role, i.text)), Some(("user".into(), "hi there".into())));
        assert_eq!(parse_feed_line(a).map(|i| i.text), Some("Hello".into()));
        assert!(parse_feed_line(tool).is_none() && parse_feed_line(meta).is_none());

        let dir = std::env::temp_dir().join(format!("aiw-feed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.jsonl");
        let a2 = a.replace("Hello", "And more").replace("10:00:05", "10:00:06");
        std::fs::write(&p, format!("{}\n{}\n{}\n{}\n{}", u, tool, a, a2, "{\"partial")).unwrap();
        let mut f = PhoneFeed::default();
        assert!(f.update(&p, None));
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[1].text, "Hello\n\nAnd more");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn args_and_trust() {
        let root = std::env::temp_dir().join(format!("aiw-sess-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("clawd-session-prompt.md"), "x").unwrap();
        let k = ClawdSessionKeeper::new(&root);
        let mut cfg = Config::default();
        cfg.clawd_session_name = "my-widget".into();
        let a = k.claude_args(&cfg, &root);
        assert_eq!(&a[..2], &["-n".to_string(), "my-widget".to_string()]);
        assert!(a.contains(&"--remote-control".to_string()) && !a.contains(&"--resume".to_string()));
        assert!(!folder_trusted(&root.join("never-trusted-folder")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
