// Incremental shared-read JSONL tail and token scanner.
// Reads only appended bytes since the previous tick and skips partial trailing lines.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use regex::Regex;

const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;

pub fn open_shared_read(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_ALL)
        .open(path)
}

pub fn read_file_tail_lines(path: &Path, max_bytes: u64) -> Vec<String> {
    let Ok(mut f) = open_shared_read(path) else {
        return Vec::new();
    };
    let Ok(meta) = f.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    if len > max_bytes {
        let _ = f.seek(SeekFrom::End(-(max_bytes as i64)));
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let txt = String::from_utf8_lossy(&buf);
    txt.lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct JsonlStats {
    pub tokens: i64,
    pub eff_tokens: i64,
    pub turns: u32,
    pub subs: u32,
}

struct CachedEntry {
    mtime: Option<SystemTime>,
    len: u64,
    offset: u64,
    skip_partial: bool,
    raw: i64,
    eff: f64,
    max_tot: i64,
    turns: u32,
    subs: u32,
    tokens: i64,
    eff_tokens: i64,
    /// Claude message ids already counted: Claude Code writes one line per content
    /// block (thinking, text, tool use), each repeating the same message's usage.
    seen_msgs: HashSet<String>,
}

struct JsonlRegexes {
    out: Regex,
    inp: Regex,
    cr1: Regex,
    cr2: Regex,
    tot: Regex,
    msg_id: Regex,
}

fn jsonl_rx() -> &'static JsonlRegexes {
    static RX: OnceLock<JsonlRegexes> = OnceLock::new();
    RX.get_or_init(|| JsonlRegexes {
        out: Regex::new(r#""output_tokens"\s*:\s*(\d+)"#).unwrap(),
        inp: Regex::new(r#""input_tokens"\s*:\s*(\d+)"#).unwrap(),
        cr1: Regex::new(r#""cache_read_input_tokens"\s*:\s*(\d+)"#).unwrap(),
        cr2: Regex::new(r#""cache_read_tokens"\s*:\s*(\d+)"#).unwrap(),
        tot: Regex::new(r#""total_tokens"\s*:\s*(\d+)"#).unwrap(),
        msg_id: Regex::new(r#""id"\s*:\s*"(msg_[^"]+)""#).unwrap(),
    })
}

#[derive(Default)]
pub struct JsonlStatsCache {
    map: HashMap<PathBuf, CachedEntry>,
}

impl JsonlStatsCache {
    pub fn get(&mut self, path: &Path, max_bytes: u64) -> JsonlStats {
        let Ok(meta) = std::fs::metadata(path) else {
            return JsonlStats::default();
        };
        let mtime = meta.modified().ok();
        let len = meta.len();

        let reset = match self.map.get(path) {
            Some(e) if e.mtime == mtime && e.len == len => {
                return JsonlStats {
                    tokens: e.tokens,
                    eff_tokens: e.eff_tokens,
                    turns: e.turns,
                    subs: e.subs,
                };
            }
            Some(e) => len < e.offset,
            None => true,
        };

        if reset {
            let start = len.saturating_sub(max_bytes);
            self.map.insert(
                path.to_path_buf(),
                CachedEntry {
                    mtime: None,
                    len: 0,
                    offset: start,
                    skip_partial: start > 0,
                    raw: 0,
                    eff: 0.0,
                    max_tot: 0,
                    turns: 0,
                    subs: 0,
                    tokens: 0,
                    eff_tokens: 0,
                    seen_msgs: HashSet::new(),
                },
            );
        }

        let Some(e) = self.map.get_mut(path) else {
            return JsonlStats::default();
        };

        if let Ok(mut f) = open_shared_read(path) {
            let to_read = len.saturating_sub(e.offset);
            if to_read > 0 && f.seek(SeekFrom::Start(e.offset)).is_ok() {
                let cap = to_read.min(8 * 1024 * 1024) as usize;
                let mut buf = vec![0u8; cap];
                let mut got = 0usize;
                while got < cap {
                    match f.read(&mut buf[got..]) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got += n,
                    }
                }
                if let Some(last_nl) = buf[..got].iter().rposition(|&b| b == b'\n') {
                    let slice = &buf[..=last_nl];
                    e.offset += (last_nl + 1) as u64;
                    let text = String::from_utf8_lossy(slice);
                    let rx = jsonl_rx();
                    for (idx, line) in text.split('\n').enumerate() {
                        if idx == 0 && e.skip_partial {
                            continue;
                        }
                        if line.contains("total_token_usage") {
                            // Codex token_count: running totals for the whole session
                            // (input/output/total), so keep the largest, never add them up
                            if let Some(m_tot) = rx.tot.captures(line) {
                                let v: i64 = m_tot[1].parse().unwrap_or(0);
                                if v > e.max_tot {
                                    e.max_tot = v;
                                }
                            }
                        } else if line.contains("output_tokens") {
                            let repeat = rx
                                .msg_id
                                .captures(line)
                                .is_some_and(|id| !e.seen_msgs.insert(id[1].to_string()));
                            if repeat {
                                // already counted from an earlier block of this message
                            } else if let Some(m_out) = rx.out.captures(line) {
                                e.turns += 1;
                                let out_v: i64 = m_out[1].parse().unwrap_or(0);
                                let in_v: i64 = rx
                                    .inp
                                    .captures(line)
                                    .and_then(|c| c[1].parse().ok())
                                    .unwrap_or(0);
                                let mut cr_v: i64 = rx
                                    .cr1
                                    .captures(line)
                                    .and_then(|c| c[1].parse().ok())
                                    .unwrap_or(0);
                                cr_v += rx
                                    .cr2
                                    .captures(line)
                                    .and_then(|c| c[1].parse().ok())
                                    .unwrap_or(0);
                                e.raw += out_v + in_v + cr_v;
                                e.eff += in_v as f64 + 5.0 * out_v as f64 + 0.05 * cr_v as f64;
                            }
                        } else if line.contains("total_tokens") {
                            if let Some(m_tot) = rx.tot.captures(line) {
                                let v: i64 = m_tot[1].parse().unwrap_or(0);
                                if v > e.max_tot {
                                    e.max_tot = v;
                                }
                            }
                        }
                        if line.contains("invoke_subagent") {
                            e.subs += 1;
                        }
                    }
                    e.skip_partial = false;
                }
            }
        }

        if e.max_tot > e.raw {
            e.tokens = e.max_tot;
            e.eff_tokens = (e.max_tot as f64 * 0.25) as i64;
        } else {
            e.tokens = e.raw;
            e.eff_tokens = e.eff as i64;
        }
        e.mtime = mtime;
        e.len = len;

        JsonlStats {
            tokens: e.tokens,
            eff_tokens: e.eff_tokens,
            turns: e.turns,
            subs: e.subs,
        }
    }
}
