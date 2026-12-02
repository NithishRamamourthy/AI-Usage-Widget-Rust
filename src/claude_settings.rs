// Order-preserving surgical reader & writer for Claude Code's `~/.claude/settings.json`.
// Ported 1:1 from lib/claude-settings.ps1:
//   - Preserves every existing key and key order (`serde_json` with `preserve_order`).
//   - Formats JSON with 2-space indents + trailing newline, UTF-8 without BOM.
//   - Creates `settings.json.clawd-bak` before the first write of a session.
//   - Refuses to overwrite a file that fails to parse as a JSON object.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_IGNORE_MERGE_ERRORS};

use crate::config::user_home_dir;
use crate::log::write_widget_log;

static BACKED_UP: AtomicBool = AtomicBool::new(false);

pub fn claude_config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        let s = d.to_string_lossy().trim().to_string();
        if !s.is_empty() {
            return PathBuf::from(s);
        }
    }
    #[cfg(test)]
    {
        return std::env::temp_dir().join("aiw-test-claude-dir-not-set");
    }
    #[allow(unreachable_code)]
    user_home_dir().join(".claude")
}

/// Held by every test that points CLAUDE_CONFIG_DIR somewhere, for as long as it does:
/// the variable is process-wide and tests run in parallel.
#[cfg(test)]
pub static TEST_CLAUDE_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn claude_settings_path() -> PathBuf {
    claude_config_dir().join("settings.json")
}

pub struct ClaudeSettingsDoc {
    pub root: Map<String, Value>,
    pub err: Option<String>,
}

pub fn load_claude_settings() -> ClaudeSettingsDoc {
    let path = claude_settings_path();
    if !path.exists() {
        return ClaudeSettingsDoc {
            root: Map::new(),
            err: None,
        };
    }
    match std::fs::read_to_string(&path) {
        Ok(txt) => {
            if txt.trim().is_empty() {
                return ClaudeSettingsDoc {
                    root: Map::new(),
                    err: None,
                };
            }
            match serde_json::from_str::<Value>(&txt) {
                Ok(Value::Object(map)) => ClaudeSettingsDoc {
                    root: map,
                    err: None,
                },
                Ok(_) => ClaudeSettingsDoc {
                    root: Map::new(),
                    err: Some("not a JSON object".to_string()),
                },
                Err(e) => ClaudeSettingsDoc {
                    root: Map::new(),
                    err: Some(e.to_string()),
                },
            }
        }
        Err(e) => ClaudeSettingsDoc {
            root: Map::new(),
            err: Some(e.to_string()),
        },
    }
}

pub fn get_claude_setting(doc: &ClaudeSettingsDoc, dotted_path: &str) -> Option<Value> {
    let mut cur_map = &doc.root;
    let parts: Vec<&str> = dotted_path.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        let val = cur_map.get(*part)?;
        if i + 1 == parts.len() {
            return Some(val.clone());
        }
        cur_map = val.as_object()?;
    }
    None
}

fn set_dotted_value(map: &mut Map<String, Value>, parts: &[&str], value: Option<Value>) {
    if parts.is_empty() {
        return;
    }
    if parts.len() == 1 {
        let key = parts[0];
        match value {
            None => {
                map.shift_remove(key);
            }
            Some(v) => {
                if let Some(existing) = map.get_mut(key) {
                    *existing = v;
                } else {
                    map.insert(key.to_string(), v);
                }
            }
        }
        return;
    }

    let head = parts[0];
    if value.is_none() {
        let mut remove_child = false;
        if let Some(Value::Object(sub)) = map.get_mut(head) {
            set_dotted_value(sub, &parts[1..], None);
            remove_child = sub.is_empty();
        }
        if remove_child {
            map.shift_remove(head);
        }
    } else {
        if !matches!(map.get(head), Some(Value::Object(_))) {
            map.insert(head.to_string(), Value::Object(Map::new()));
        }
        if let Some(Value::Object(sub)) = map.get_mut(head) {
            set_dotted_value(sub, &parts[1..], value);
        }
    }
}

pub fn set_claude_settings(changes: &[(&str, Option<Value>)]) -> bool {
    let mut doc = load_claude_settings();
    if doc.err.is_some() {
        return false;
    }
    for &(path, ref val_opt) in changes {
        let parts: Vec<&str> = path.split('.').collect();
        set_dotted_value(&mut doc.root, &parts, val_opt.clone());
    }

    let file = claude_settings_path();
    if !BACKED_UP.load(Ordering::Acquire) && file.exists() {
        let bak = PathBuf::from(format!("{}.clawd-bak", file.display()));
        if std::fs::copy(&file, &bak).is_ok() {
            BACKED_UP.store(true, Ordering::Release);
        }
    }
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let Ok(pretty) = serde_json::to_string_pretty(&Value::Object(doc.root)) else {
        return false;
    };
    let payload = format!("{}\n", pretty);
    let tmp = PathBuf::from(format!("{}.clawd-tmp", file.display()));
    if let Err(e) = std::fs::write(&tmp, payload.as_bytes()) {
        write_widget_log("settings.json", &e.to_string());
        return false;
    }

    let ok = if file.exists() {
        let dst_w: Vec<u16> = OsStr::new(&file)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let tmp_w: Vec<u16> = OsStr::new(&tmp)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            ReplaceFileW(
                PCWSTR(dst_w.as_ptr()),
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR::null(),
                REPLACEFILE_IGNORE_MERGE_ERRORS,
                None,
                None,
            )
            .is_ok()
        }
    } else {
        std::fs::rename(&tmp, &file).is_ok()
    };

    if !ok {
        // Fallback rename if ReplaceFileW failed across locks
        if std::fs::rename(&tmp, &file).is_ok() {
            return true;
        }
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

#[derive(Clone, Debug)]
pub enum CcControlKind {
    SectionHeader(&'static str),
    Toggle {
        key: &'static str,
        label: &'static str,
        tip: &'static str,
        default_val: bool,
    },
    Choice {
        key: &'static str,
        label: &'static str,
        tip: &'static str,
        options: &'static [(&'static str, &'static str)],
        default_val: &'static str,
    },
    Attribution {
        label: &'static str,
        tip: &'static str,
    },
    Days {
        key: &'static str,
        label: &'static str,
        tip: &'static str,
        steps: &'static [i64],
        default_val: i64,
    },
}

pub const CLAUDE_CODE_ITEMS: &[CcControlKind] = &[
    CcControlKind::SectionHeader("MODEL AND PERMISSIONS"),
    CcControlKind::Choice {
        key: "model",
        label: "Model of new sessions",
        tip: "/model still switches it within a session. Default is your account's model.",
        options: &[
            ("", "Default"),
            ("opus", "opus"),
            ("sonnet", "sonnet"),
            ("haiku", "haiku"),
            ("fable", "fable"),
        ],
        default_val: "",
    },
    CcControlKind::Toggle {
        key: "fastMode",
        label: "Fast mode",
        tip: "The same Opus, answering faster at a higher per-token price; needs extra usage on. /fast toggles it.",
        default_val: false,
    },
    CcControlKind::Choice {
        key: "language",
        label: "Language of answers",
        tip: "Claude answers in it by default; also voice dictation and tab titles.",
        options: &[
            ("", "Default"),
            ("english", "English"),
            ("russian", "Russian"),
            ("french", "French"),
            ("portuguese", "Portuguese"),
            ("spanish", "Spanish"),
        ],
        default_val: "",
    },
    CcControlKind::Choice {
        key: "permissions.defaultMode",
        label: "Permission mode at start",
        tip: "Shift+Tab switches it within a session.",
        options: &[
            ("default", "Ask"),
            ("acceptEdits", "Accept edits"),
            ("plan", "Plan"),
            ("auto", "Auto"),
        ],
        default_val: "default",
    },
    CcControlKind::SectionHeader("WORK"),
    CcControlKind::Toggle {
        key: "autoCompactEnabled",
        label: "Compact the context when it fills up",
        tip: "Off: the session stops at the limit until you run /compact or /clear.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "autoMemoryEnabled",
        label: "Auto memory",
        tip: "Claude saves what is worth remembering about a project to ~/.claude/projects/<project>/memory.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "fileCheckpointingEnabled",
        label: "Checkpoints for /rewind",
        tip: "Snapshots of edited files, so that /rewind (Esc Esc) can bring them back.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "awaySummaryEnabled",
        label: "Recap after you were away",
        tip: "A one-line summary of the session when you come back after a few minutes.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "respondToBashCommands",
        label: "Answer ! commands",
        tip: "Off: the output of a !command only goes to the context, without a reply.",
        default_val: true,
    },
    CcControlKind::Attribution {
        label: "Claude's byline in commits and PRs",
        tip: "The Co-Authored-By line in commits and the line under pull requests.",
    },
    CcControlKind::Days {
        key: "cleanupPeriodDays",
        label: "Keep sessions",
        tip: "Older transcripts, backups and snapshots are deleted - and /resume no longer finds them.",
        steps: &[7, 14, 30, 60, 90, 180, 365],
        default_val: 30,
    },
    CcControlKind::Choice {
        key: "autoUpdatesChannel",
        label: "Updates",
        tip: "Stable is about a week behind and skips versions with major regressions.",
        options: &[("latest", "Latest"), ("stable", "Stable")],
        default_val: "latest",
    },
    CcControlKind::SectionHeader("TERMINAL"),
    CcControlKind::Choice {
        key: "theme",
        label: "Theme",
        tip: "Claude Code terminal color palette.",
        options: &[
            ("auto", "Like the terminal"),
            ("dark", "Dark"),
            ("light", "Light"),
            ("dark-daltonized", "Dark, colorblind"),
            ("light-daltonized", "Light, colorblind"),
            ("dark-ansi", "Dark, 16 colors"),
            ("light-ansi", "Light, 16 colors"),
        ],
        default_val: "dark",
    },
    CcControlKind::Choice {
        key: "tui",
        label: "Rendering",
        tip: "Fullscreen: no flicker, scrolling within the window. Classic: the terminal's own scrollback.",
        options: &[("", "Default"), ("fullscreen", "Fullscreen"), ("default", "Classic")],
        default_val: "",
    },
    CcControlKind::Choice {
        key: "outputStyle",
        label: "Answer style",
        tip: "Explanatory adds insights, Learning leaves parts for you, Proactive acts with fewer questions.",
        options: &[
            ("", "Default"),
            ("Proactive", "Proactive"),
            ("Explanatory", "Explanatory"),
            ("Learning", "Learning"),
        ],
        default_val: "",
    },
    CcControlKind::Choice {
        key: "viewMode",
        label: "Transcript",
        tip: "Ctrl+O switches it within a session.",
        options: &[
            ("", "Default"),
            ("default", "Normal"),
            ("verbose", "Verbose"),
            ("focus", "Focus"),
        ],
        default_val: "",
    },
    CcControlKind::Choice {
        key: "editorMode",
        label: "Input keys",
        tip: "Normal or Vim keybindings.",
        options: &[("normal", "Normal"), ("vim", "Vim")],
        default_val: "normal",
    },
    CcControlKind::Toggle {
        key: "spinnerTipsEnabled",
        label: "Tips while Claude works",
        tip: "",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "showTurnDuration",
        label: "Turn duration after an answer",
        tip: "\"Cooked for 1m 6s\" under each answer.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "showThinkingSummaries",
        label: "Thinking summaries",
        tip: "Shown on Ctrl+O; without it, thinking is hidden.",
        default_val: false,
    },
    CcControlKind::Toggle {
        key: "terminalProgressBarEnabled",
        label: "Progress in the terminal's tab",
        tip: "Where the terminal supports it: ConEmu, Ghostty, iTerm2.",
        default_val: true,
    },
    CcControlKind::Toggle {
        key: "prefersReducedMotion",
        label: "Fewer animations",
        tip: "",
        default_val: false,
    },
    CcControlKind::SectionHeader("REMOTE CONTROL AND PHONE"),
    CcControlKind::Toggle {
        key: "remoteControlAtStartup",
        label: "Remote Control in every session",
        tip: "Each interactive session connects to claude.ai and the app by itself.",
        default_val: false,
    },
    CcControlKind::Toggle {
        key: "agentPushNotifEnabled",
        label: "Pushes from Claude",
        tip: "Claude may notify your phone when a long task is done.",
        default_val: false,
    },
    CcControlKind::Toggle {
        key: "inputNeededNotifEnabled",
        label: "Push when an answer is needed",
        tip: "A push to your phone when a permission prompt or question is waiting.",
        default_val: false,
    },
];
