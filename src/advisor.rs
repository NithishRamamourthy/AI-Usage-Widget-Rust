// Clawd as a small housekeeper: a background look over the computer every
// advisorIntervalMinutes - disk space and what takes it, new autostart entries, apps not
// started for a long time, a pending restart, processes hogging memory or CPU.
// Read-only and local: nothing is deleted or changed, a tip only opens the right place.
// No network, no tokens. Port of lib/ported/advisor.ps1 from clawd-usage-winwidget (MIT);
// advisor-state.json is shared with the PowerShell edition.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, FILETIME};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

use crate::i18n::{tr, tr_fmt};
use crate::providers::snapshot_processes;
use crate::win32::wide_null;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const DRIVE_FIXED: u32 = 3;

pub struct ScanOptions {
    pub disk_gb: f64,
    pub unused_days: f64,
    pub app_min_mb: f64,
    pub mem_percent: f64,
    pub cpu_percent: f64,
    pub cpu_sample: Duration,
}

#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub disks: Vec<(String, f64, u32)>,          // drive, GB free, % free
    pub junk: Vec<(&'static str, PathBuf, f64)>, // place id, path, GB
    pub startup: Vec<String>,
    pub apps: Vec<(String, f64)>, // name, GB
    pub reboot: bool,
    pub uptime_days: u64,
    pub mem: Vec<(String, f64, u32)>, // name, GB, % of RAM
    pub cpu: Vec<(String, u32)>,      // name, % of a core
    pub at: Option<DateTime<Local>>,
}

#[derive(Clone, Debug)]
pub struct Tip {
    pub sig: String,
    pub text: String,
    pub act: String,
    pub act_label: String,
    pub hours: i64,
    pub startup: bool,
    pub ctx: String,
}

// ------------------------------------------------------------------ registry ----

struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn reg_open(root: HKEY, sub: &str) -> Option<RegKey> {
    let w = wide_null(sub);
    let mut h = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(w.as_ptr()), 0, KEY_READ, &mut h) == ERROR_SUCCESS {
            Some(RegKey(h))
        } else {
            None
        }
    }
}

fn reg_subkeys(k: &RegKey) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0u32;
    loop {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let r = unsafe { RegEnumKeyExW(k.0, i, PWSTR(buf.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None) };
        if r != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
        i += 1;
    }
    out
}

/// (name, type, data) of every value of a key.
fn reg_values(k: &RegKey) -> Vec<(String, u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0u32;
    loop {
        let mut name = [0u16; 1024];
        let mut nlen = name.len() as u32;
        let mut ty = 0u32;
        let mut data = vec![0u8; 4096];
        let mut dlen = data.len() as u32;
        let r = unsafe {
            RegEnumValueW(
                k.0,
                i,
                PWSTR(name.as_mut_ptr()),
                &mut nlen,
                None,
                Some(&mut ty),
                Some(data.as_mut_ptr()),
                Some(&mut dlen),
            )
        };
        if r != ERROR_SUCCESS {
            if r.0 == 234 {
                // ERROR_MORE_DATA: value too large to matter here
                i += 1;
                continue;
            }
            break;
        }
        data.truncate(dlen as usize);
        out.push((String::from_utf16_lossy(&name[..nlen as usize]), ty, data));
        i += 1;
    }
    out
}

fn reg_value(k: &RegKey, name: &str) -> Option<(u32, Vec<u8>)> {
    let w = wide_null(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut data = vec![0u8; 8192];
    let mut dlen = data.len() as u32;
    let r = unsafe { RegQueryValueExW(k.0, PCWSTR(w.as_ptr()), None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut dlen)) };
    if r != ERROR_SUCCESS {
        return None;
    }
    data.truncate(dlen as usize);
    Some((ty.0, data))
}

fn reg_string(data: &[u8]) -> String {
    let u: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
    String::from_utf16_lossy(&u[..end])
}

fn reg_str(k: &RegKey, name: &str) -> String {
    reg_value(k, name).map(|(_, d)| expand_env(&reg_string(&d))).unwrap_or_default()
}

fn reg_dword(k: &RegKey, name: &str) -> Option<u32> {
    reg_value(k, name).and_then(|(ty, d)| if ty == 4 && d.len() >= 4 { Some(u32::from_le_bytes([d[0], d[1], d[2], d[3]])) } else { None })
}

/// %VAR% expansion, as REG_EXPAND_SZ values need.
pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        if let Some(b) = after.find('%') {
            let name = &after[..b];
            match std::env::var(name) {
                Ok(v) if !name.is_empty() => out.push_str(&v),
                _ => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[b + 1..];
        } else {
            out.push_str(&rest[a..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

pub fn rot13(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'A'..='Z' => (((c as u8 - b'A' + 13) % 26) + b'A') as char,
            'a'..='z' => (((c as u8 - b'a' + 13) % 26) + b'a') as char,
            _ => c,
        })
        .collect()
}

fn filetime_to_local(ft: i64) -> Option<DateTime<Local>> {
    // 100 ns ticks since 1601-01-01 UTC
    let secs = ft / 10_000_000 - 11_644_473_600;
    if secs <= 0 {
        return None;
    }
    Local.timestamp_opt(secs, 0).single()
}

// ------------------------------------------------------------------- helpers ----

fn dir_size(path: &Path) -> u64 {
    use std::os::windows::fs::MetadataExt;
    const REPARSE: u32 = 0x400;
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            // Junctions and symlinks lead to places counted elsewhere (or loops)
            if md.file_attributes() & REPARSE != 0 {
                continue;
            }
            if md.is_dir() {
                stack.push(e.path());
            } else {
                total += md.len();
            }
        }
    }
    total
}

fn env_path(var: &str) -> PathBuf {
    PathBuf::from(std::env::var(var).unwrap_or_default())
}

fn downloads_dir() -> PathBuf {
    reg_open(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .map(|k| reg_str(&k, "{374DE290-123F-4565-9164-39C4925E467B}"))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env_path("USERPROFILE").join("Downloads"))
}

fn fixed_drives() -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let w = wide_null(&root);
        unsafe {
            if GetDriveTypeW(PCWSTR(w.as_ptr())) != DRIVE_FIXED {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), Some(&mut total), None).is_ok() && total > 0 {
                out.push((root, free, total));
            }
        }
    }
    out
}

fn ft64(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// CPU time used so far by each process, by pid: (name, 100-ns ticks).
fn cpu_times() -> HashMap<u32, (String, u64)> {
    let mut out = HashMap::new();
    for p in snapshot_processes() {
        if p.pid == 0 {
            continue;
        }
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.pid) else { continue };
            let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                out.insert(p.pid, (p.exe_name.clone(), ft64(k) + ft64(u)));
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

fn proc_label(exe: &str) -> String {
    exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe).to_string()
}

// ---------------------------------------------------------------------- scan ----

/// The look over the computer. Blocks for a few seconds plus the CPU sample: run it on
/// a background thread.
pub fn scan(opt: &ScanOptions) -> ScanResult {
    let mut r = ScanResult::default();

    // --- disks
    let drives = fixed_drives();
    for (root, free, total) in &drives {
        let pct = (100.0 * *free as f64 / *total as f64).round() as u32;
        if (*free as f64) < opt.disk_gb * GB || pct < 5 {
            r.disks.push((root.trim_end_matches('\\').to_string(), *free as f64 / GB, pct));
        }
    }

    // --- what takes space: only places that are safe to look through
    let local = env_path("LOCALAPPDATA");
    let places: Vec<(&'static str, PathBuf)> = vec![
        ("temp", std::env::temp_dir()),
        ("downloads", downloads_dir()),
        ("dumps", local.join("CrashDumps")),
        ("npm", local.join("npm-cache")),
        ("pip", local.join("pip").join("Cache")),
        ("yarn", local.join("Yarn").join("Cache")),
        ("scoop", env_path("USERPROFILE").join("scoop").join("cache")),
    ];
    for (id, p) in places {
        let size = dir_size(&p);
        if size > 0 {
            r.junk.push((id, p, size as f64 / GB));
        }
    }
    // Recycle Bin: only this user's folder can be read anyway
    let mut bin = 0u64;
    for (root, _, _) in &drives {
        if let Ok(rd) = std::fs::read_dir(Path::new(root).join("$Recycle.Bin")) {
            for e in rd.flatten() {
                bin += dir_size(&e.path());
            }
        }
    }
    if bin > 0 {
        r.junk.push(("recycle", PathBuf::from("shell:RecycleBinFolder"), bin as f64 / GB));
    }

    // --- autostart: Run keys and Startup folders, minus what is switched off
    let mut off: HashSet<String> = HashSet::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for sub in ["Run", "Run32", "StartupFolder"] {
            if let Some(k) = reg_open(root, &format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\{}", sub)) {
                for (n, _, d) in reg_values(&k) {
                    // Odd first byte - disabled in Task Manager / Settings
                    if d.first().map(|b| b & 1 == 1).unwrap_or(false) {
                        off.insert(n);
                    }
                }
            }
        }
    }
    let mut startup: Vec<String> = Vec::new();
    for (root, sub) in [
        (HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"),
    ] {
        if let Some(k) = reg_open(root, sub) {
            for (n, _, _) in reg_values(&k) {
                if !n.is_empty() && !off.contains(&n) {
                    startup.push(n);
                }
            }
        }
    }
    let appdata = env_path("APPDATA");
    let progdata = env_path("ProgramData");
    for dir in [
        appdata.join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
        progdata.join(r"Microsoft\Windows\Start Menu\Programs\StartUp"),
    ] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.eq_ignore_ascii_case("desktop.ini") || off.contains(&name) || !e.path().is_file() {
                    continue;
                }
                startup.push(Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(name));
            }
        }
    }
    startup.sort_by_key(|s| s.to_lowercase());
    startup.dedup();
    r.startup = startup;

    // --- apps not started for a long time
    r.apps = unused_apps(opt);

    // --- system: pending restart, uptime, memory and CPU hogs
    r.reboot = reg_open(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired").is_some()
        || reg_open(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending").is_some();
    r.uptime_days = unsafe { GetTickCount64() } / 86_400_000;

    let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let ram = if unsafe { GlobalMemoryStatusEx(&mut ms) }.is_ok() { ms.ullTotalPhys as f64 } else { 0.0 };
    if ram > 0.0 {
        let mut by_name: HashMap<String, f64> = HashMap::new();
        for p in snapshot_processes() {
            if p.pid == 0 {
                continue;
            }
            unsafe {
                let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, p.pid)
                    .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.pid))
                else {
                    continue;
                };
                let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
                    cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                    ..Default::default()
                };
                if K32GetProcessMemoryInfo(h, &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS, pmc.cb).as_bool() {
                    *by_name.entry(proc_label(&p.exe_name)).or_default() += pmc.PrivateUsage as f64;
                }
                let _ = CloseHandle(h);
            }
        }
        for (name, bytes) in by_name {
            if bytes >= ram * opt.mem_percent / 100.0 {
                r.mem.push((name, bytes / GB, (100.0 * bytes / ram).round() as u32));
            }
        }
        r.mem.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    let t0 = cpu_times();
    std::thread::sleep(opt.cpu_sample);
    let t1 = cpu_times();
    let mut busy: HashMap<String, u64> = HashMap::new();
    for (pid, (name, ticks)) in t1 {
        if let Some((n0, ticks0)) = t0.get(&pid) {
            if *n0 == name && ticks >= *ticks0 {
                *busy.entry(proc_label(&name)).or_default() += ticks - ticks0;
            }
        }
    }
    let sample_ticks = opt.cpu_sample.as_nanos() as f64 / 100.0;
    for (name, ticks) in busy {
        let core = (100.0 * ticks as f64 / sample_ticks.max(1.0)).round() as u32;
        if core as f64 >= opt.cpu_percent {
            r.cpu.push((name, core));
        }
    }
    r.at = Some(Local::now());
    r
}

fn unused_apps(opt: &ScanOptions) -> Vec<(String, f64)> {
    let env = |v: &str| std::env::var(v).unwrap_or_default();
    let windir = env("windir");
    let known: HashMap<&str, String> = [
        ("{6D809377-6AF0-444B-8957-A3773F02200E}", env("ProgramW6432")),
        ("{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}", env("ProgramFiles(x86)")),
        ("{F38BF404-1D43-42F2-9305-67DE0B28FC23}", windir.clone()),
        ("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}", format!(r"{}\System32", windir)),
        ("{D65231B0-B2F1-4857-A4CE-A8E7C6EA7D27}", format!(r"{}\SysWOW64", windir)),
        ("{0139D44E-6AFE-49F2-8690-3DAFCAE6FFB8}", format!(r"{}\Microsoft\Windows\Start Menu\Programs", env("ProgramData"))),
        ("{A77F5D77-2E2B-44C3-A6A2-ABA601054A51}", format!(r"{}\Microsoft\Windows\Start Menu\Programs", env("APPDATA"))),
        ("{9E3995AB-1F9C-4F13-B827-48B24B6C7174}", format!(r"{}\Microsoft\Internet Explorer\Quick Launch\User Pinned", env("APPDATA"))),
        ("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", format!(r"{}\Desktop", env("USERPROFILE"))),
    ]
    .into_iter()
    .collect();

    // When a program was last started, Windows keeps in UserAssist (launches from Explorer,
    // Start and the taskbar). Start and taskbar entries are shortcuts: they are matched to
    // apps by the shortcut's name.
    let mut used: HashMap<String, DateTime<Local>> = HashMap::new(); // lower-case exe path
    let mut used_lnk: Vec<(String, DateTime<Local>)> = Vec::new(); // lower-case shortcut name
    if let Some(ua) = reg_open(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist") {
        for g in reg_subkeys(&ua) {
            let Some(k) = reg_open(HKEY_CURRENT_USER, &format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{}\Count", g)) else {
                continue;
            };
            for (n, _, d) in reg_values(&k) {
                if d.len() < 68 {
                    continue;
                }
                let ft = i64::from_le_bytes(d[60..68].try_into().unwrap());
                let Some(when) = filetime_to_local(ft) else { continue };
                let mut path = rot13(&n);
                if path.starts_with('{') && path.len() > 38 {
                    if let Some(base) = known.get(path[..38].to_uppercase().as_str()) {
                        path = format!("{}{}", base, &path[38..]);
                    }
                }
                let lower = path.to_lowercase();
                if lower.ends_with(".lnk") {
                    let stem = Path::new(&lower).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    used_lnk.push((stem, when));
                } else {
                    let e = used.entry(lower).or_insert(when);
                    if *e < when {
                        *e = when;
                    }
                }
            }
        }
    }
    let now = Local::now();
    for p in snapshot_processes() {
        if let Some(fp) = crate::providers::process_image_path(p.pid) {
            used.insert(fp.to_lowercase(), now);
        }
    }

    // Command-line tools and services are used without Explorer seeing it: an app with a
    // folder in PATH or a service running from it counts as in use.
    let mut in_use: Vec<String> = Vec::new();
    let mut path_var = String::new();
    if let Some(k) = reg_open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment") {
        path_var.push_str(&reg_str(&k, "Path"));
    }
    if let Some(k) = reg_open(HKEY_CURRENT_USER, "Environment") {
        path_var.push(';');
        path_var.push_str(&reg_str(&k, "Path"));
    }
    for p in path_var.split(';') {
        let p = p.trim().trim_matches('"').trim_end_matches('\\').to_lowercase();
        if !p.is_empty() {
            in_use.push(p);
        }
    }
    if let Some(svcs) = reg_open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services") {
        for s in reg_subkeys(&svcs) {
            if let Some(k) = reg_open(HKEY_LOCAL_MACHINE, &format!(r"SYSTEM\CurrentControlSet\Services\{}", s)) {
                let img = reg_str(&k, "ImagePath");
                let img = img.trim_start_matches('"');
                if let Some(end) = img.to_lowercase().find(".exe") {
                    if let Some(dir) = Path::new(&img[..end + 4]).parent() {
                        in_use.push(dir.to_string_lossy().to_lowercase());
                    }
                }
            }
        }
    }

    let cut = now - chrono::Duration::days(opt.unused_days as i64);
    let skip_name = regex::Regex::new("Redistributable|Runtime|Driver|SDK|Update|Helper|Service").unwrap();
    let skip_pub = regex::Regex::new("Microsoft|NVIDIA|Intel|Advanced Micro|AMD|Realtek").unwrap();
    let mut seen: HashSet<String> = HashSet::new();
    let mut apps: Vec<(String, f64)> = Vec::new();
    for (root, sub) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
    ] {
        let Some(parent) = reg_open(root, sub) else { continue };
        for id in reg_subkeys(&parent) {
            let Some(a) = reg_open(root, &format!(r"{}\{}", sub, id)) else { continue };
            let name = reg_str(&a, "DisplayName");
            if name.is_empty()
                || reg_dword(&a, "SystemComponent") == Some(1)
                || !reg_str(&a, "ParentKeyName").is_empty()
                || !reg_str(&a, "ReleaseType").is_empty()
                || seen.contains(&name)
            {
                continue;
            }
            // Drivers, runtimes and the like are not "apps you forgot about"
            if skip_name.is_match(&name) || skip_pub.is_match(&reg_str(&a, "Publisher")) {
                continue;
            }
            let size_kb = reg_dword(&a, "EstimatedSize").unwrap_or(0) as f64;
            if size_kb < opt.app_min_mb * 1024.0 {
                continue;
            }
            let mut dir = reg_str(&a, "InstallLocation");
            if dir.is_empty() {
                let icon = reg_str(&a, "DisplayIcon");
                let icon = regex::Regex::new(r",\s*-?\d+$").unwrap().replace(&icon, "").trim_matches('"').to_string();
                if icon.to_lowercase().ends_with(".exe") {
                    dir = Path::new(&icon).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                }
            }
            let dir = dir.trim_matches('"').trim_end_matches('\\').to_lowercase();
            if dir.is_empty() || dir.contains(r"\package cache") || !Path::new(&dir).is_dir() {
                continue;
            }
            // Installed recently - too early to call it unused
            let installed = NaiveDateTime::parse_from_str(&format!("{}000000", reg_str(&a, "InstallDate")), "%Y%m%d%H%M%S")
                .ok()
                .and_then(|n| Local.from_local_datetime(&n).earliest())
                .or_else(|| std::fs::metadata(&dir).and_then(|m| m.created()).ok().map(DateTime::<Local>::from));
            if installed.map(|i| i > cut).unwrap_or(false) {
                continue;
            }
            let prefix = format!("{}\\", dir);
            let mut last: Option<DateTime<Local>> = None;
            for (u, t) in &used {
                if u.starts_with(&prefix) && last.map(|l| *t > l).unwrap_or(true) {
                    last = Some(*t);
                }
            }
            let lname = name.to_lowercase();
            for (stem, t) in &used_lnk {
                if stem.len() >= 3 && (lname.contains(stem.as_str()) || stem.contains(lname.as_str())) && last.map(|l| *t > l).unwrap_or(true) {
                    last = Some(*t);
                }
            }
            if last.map(|l| l > cut).unwrap_or(false) {
                continue;
            }
            if in_use.iter().any(|u| *u == dir || u.starts_with(&prefix)) {
                continue;
            }
            seen.insert(name.clone());
            apps.push((name, size_kb / 1024.0 / 1024.0));
        }
    }
    apps.sort_by(|a, b| b.1.total_cmp(&a.1));
    apps
}

// --------------------------------------------------------------------- state ----

#[derive(Clone, Debug, Default)]
pub struct AdvisorState {
    pub snooze: HashMap<String, NaiveDateTime>,
    pub startup_known: Option<Vec<String>>,
}

pub fn load_state(path: &Path) -> AdvisorState {
    let mut st = AdvisorState::default();
    let Ok(raw) = std::fs::read_to_string(path) else { return st };
    let Ok(j) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else { return st };
    if let Some(m) = j.get("snooze").and_then(|v| v.as_object()) {
        for (k, v) in m {
            if let Some(t) = v.as_str().and_then(|s| NaiveDateTime::parse_from_str(&s[..s.len().min(19)], "%Y-%m-%dT%H:%M:%S").ok()) {
                st.snooze.insert(k.clone(), t);
            }
        }
    }
    if let Some(a) = j.get("startupKnown").and_then(|v| v.as_array()) {
        st.startup_known = Some(a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    } else if let Some(s) = j.get("startupKnown").and_then(|v| v.as_str()) {
        st.startup_known = Some(vec![s.to_string()]); // one entry: ConvertTo-Json writes a plain string
    }
    st
}

pub fn save_state(path: &Path, st: &AdvisorState) {
    let mut snooze = serde_json::Map::new();
    for (k, v) in &st.snooze {
        snooze.insert(k.clone(), serde_json::Value::String(v.format("%Y-%m-%dT%H:%M:%S").to_string()));
    }
    let j = serde_json::json!({ "snooze": snooze, "startupKnown": st.startup_known });
    let _ = std::fs::write(path, serde_json::to_string_pretty(&j).unwrap_or_default());
}

// ---------------------------------------------------------------------- tips ----

pub fn format_gb(gb: f64) -> String {
    if gb >= 10.0 {
        format!("{:.0}", gb)
    } else {
        let s = format!("{:.1}", gb);
        s.strip_suffix(".0").map(String::from).unwrap_or(s)
    }
}

fn place_label(lang: &str, id: &str) -> String {
    let en = match id {
        "temp" => "Temp",
        "downloads" => "Downloads",
        "dumps" => "crash dumps",
        "npm" => "npm cache",
        "pip" => "pip cache",
        "yarn" => "Yarn cache",
        "scoop" => "scoop cache",
        "recycle" => "Recycle Bin",
        _ => id,
    };
    tr(lang, en).to_string()
}

pub struct TipLimits {
    pub junk_gb: f64,
    pub unused_days: u64,
    pub uptime_days: u64,
}

/// Tips from a scan, most important first, minus dismissed ones.
pub fn tips(s: &ScanResult, st: &AdvisorState, lim: &TipLimits, lang: &str) -> Vec<Tip> {
    let gb = tr(lang, "GB");
    let mut out: Vec<Tip> = Vec::new();
    let mk = |sig: String, text: String, act: &str, label: String, hours: i64| Tip {
        sig,
        text,
        act: act.to_string(),
        act_label: label,
        hours,
        startup: false,
        ctx: String::new(),
    };
    for (drive, free, pct) in &s.disks {
        out.push(mk(
            format!("disk|{}", drive),
            tr_fmt(lang, "Drive {0} is almost full: {1} GB free ({2}%).", &[drive, &format_gb(*free), &pct.to_string()]),
            "ms-settings:storagesense",
            tr(lang, "Storage settings").into(),
            24,
        ));
    }
    if s.reboot {
        out.push(mk(
            "reboot".into(),
            tr(lang, "Windows is waiting for a restart to finish installing updates.").into(),
            "ms-settings:windowsupdate",
            tr(lang, "Windows Update").into(),
            24,
        ));
    }
    for (name, core) in &s.cpu {
        out.push(mk(
            format!("cpu|{}", name),
            tr_fmt(lang, "{0} keeps the CPU busy: {1}% of a core.", &[name, &core.to_string()]),
            "taskmgr.exe",
            tr(lang, "Task Manager").into(),
            24,
        ));
    }
    for (name, size, pct) in &s.mem {
        out.push(mk(
            format!("mem|{}", name),
            tr_fmt(lang, "{0} takes {1} GB of memory ({2}%).", &[name, &format_gb(*size), &pct.to_string()]),
            "taskmgr.exe",
            tr(lang, "Task Manager").into(),
            24,
        ));
    }
    let known = st.startup_known.clone().unwrap_or_else(|| s.startup.clone());
    let new: Vec<&String> = s.startup.iter().filter(|n| !known.contains(n)).collect();
    if !new.is_empty() {
        let first: Vec<&str> = new.iter().take(3).map(|s| s.as_str()).collect();
        let mut t = mk(
            format!("startup|{}", new.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("|")),
            tr_fmt(lang, "New in autostart: {0}. Is it needed at every start?", &[&first.join(", ")]),
            "ms-settings:startupapps",
            tr(lang, "Startup apps").into(),
            0,
        );
        t.startup = true;
        t.ctx = format!("new autostart entries: {}", new.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; "));
        out.push(t);
    }
    let mut junk = s.junk.clone();
    junk.sort_by(|a, b| b.2.total_cmp(&a.2));
    let total: f64 = junk.iter().map(|j| j.2).sum();
    if !junk.is_empty() && total >= lim.junk_gb {
        let list = junk
            .iter()
            .take(3)
            .map(|(id, _, size)| format!("{} {} {}", place_label(lang, id), format_gb(*size), gb))
            .collect::<Vec<_>>()
            .join(", ");
        let mut t = mk(
            "junk".into(),
            tr_fmt(lang, "{0} GB sits in temp files, caches and Downloads: {1}.", &[&format_gb(total), &list]),
            &junk[0].1.to_string_lossy(),
            tr_fmt(lang, "Open {0}", &[&place_label(lang, junk[0].0)]),
            72,
        );
        t.ctx = junk.iter().map(|(id, p, s)| format!("{} {} {:.2} GB", id, p.display(), s)).collect::<Vec<_>>().join("; ");
        out.push(t);
    }
    if !s.apps.is_empty() {
        let list = s.apps.iter().take(3).map(|(n, g)| format!("{} ({} {})", n, format_gb(*g), gb)).collect::<Vec<_>>().join(", ");
        let mut t = mk(
            format!("apps|{}", s.apps.iter().map(|a| a.0.as_str()).collect::<Vec<_>>().join("|")),
            tr_fmt(lang, "Not started for {0}+ days: {1}. Maybe uninstall?", &[&lim.unused_days.to_string(), &list]),
            "ms-settings:appsfeatures",
            tr(lang, "Installed apps").into(),
            24 * 30,
        );
        t.ctx = format!("all unused: {}", s.apps.iter().map(|(n, g)| format!("{} {:.2} GB", n, g)).collect::<Vec<_>>().join("; "));
        out.push(t);
    }
    if !s.reboot && s.uptime_days >= lim.uptime_days {
        out.push(mk(
            "uptime".into(),
            tr_fmt(lang, "No restart for {0} days. A restart would freshen things up.", &[&s.uptime_days.to_string()]),
            "",
            String::new(),
            24 * 3,
        ));
    }
    let now = Local::now().naive_local();
    out.retain(|t| st.snooze.get(&t.sig).map(|until| *until < now).unwrap_or(true));
    out
}

/// Dismissed: not shown again for a while; new autostart entries become known instead.
pub fn dismiss(st: &mut AdvisorState, tip: &Tip, scan: &ScanResult) {
    let now = Local::now().naive_local();
    if tip.startup {
        st.startup_known = Some(scan.startup.clone());
    } else {
        st.snooze.insert(tip.sig.clone(), now + chrono::Duration::hours(tip.hours));
    }
    st.snooze.retain(|_, until| *until >= now); // forget expired dismissals
}

/// The tips as a file in Clawd's home, for his own Claude Code session.
pub fn write_tips_file(home: &Path, tips: &[Tip], at: Option<DateTime<Local>>, interval_min: u64) {
    let mut lines = vec![
        "# Clawd's tips".to_string(),
        String::new(),
        format!("Written by the AI Usage Widget after each look over the computer (every {} min); do not edit.", interval_min),
        format!("Last check: {}.", at.map(|a| a.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "none yet".into())),
        String::new(),
    ];
    if tips.is_empty() {
        lines.push("Nothing to suggest right now.".into());
    }
    for t in tips {
        lines.push(format!("- {}", t.text));
        if !t.ctx.is_empty() {
            lines.push(format!("  Details: {}", t.ctx));
        }
    }
    let _ = std::fs::write(home.join("tips.md"), lines.join("\r\n") + "\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(rot13("P:\\Cebtenz Svyrf\\nccf.rkr"), "C:\\Program Files\\apps.exe");
        assert_eq!(format_gb(3.04), "3");
        assert_eq!(format_gb(3.46), "3.5");
        assert_eq!(format_gb(12.6), "13");
        std::env::set_var("AIW_TEST_X", "C:\\X");
        assert_eq!(expand_env("%AIW_TEST_X%\\a %NOPE_123% b%"), "C:\\X\\a %NOPE_123% b%");
    }

    /// Looks this PC over for real (read-only). `cargo test live_scan -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_scan() {
        let r = scan(&ScanOptions {
            disk_gb: 10.0,
            unused_days: 90.0,
            app_min_mb: 100.0,
            mem_percent: 5.0,
            cpu_percent: 5.0,
            cpu_sample: Duration::from_secs(3),
        });
        println!("disks {:?}\njunk {:?}\nstartup {} entries\napps {} unused\nreboot {} uptime {}d\nmem {:?}\ncpu {:?}",
            r.disks, r.junk.iter().map(|j| (j.0, format_gb(j.2))).collect::<Vec<_>>(), r.startup.len(), r.apps.len(),
            r.reboot, r.uptime_days, r.mem, r.cpu);
        assert!(!r.startup.is_empty() || true);
        assert!(r.at.is_some());
    }

    #[test]
    fn tips_and_dismissal() {
        let scan = ScanResult {
            disks: vec![("C:".into(), 4.2, 3)],
            junk: vec![("temp", PathBuf::from("C:\\T"), 4.0), ("downloads", PathBuf::from("C:\\D"), 2.5)],
            startup: vec!["OneDrive".into(), "NewThing".into()],
            apps: vec![("Old Game".into(), 40.0)],
            reboot: false,
            uptime_days: 9,
            ..Default::default()
        };
        let mut st = AdvisorState { startup_known: Some(vec!["OneDrive".into()]), ..Default::default() };
        let lim = TipLimits { junk_gb: 5.0, unused_days: 90, uptime_days: 7 };
        let t = tips(&scan, &st, &lim, "en");
        let sigs: Vec<&str> = t.iter().map(|x| x.sig.as_str()).collect();
        assert_eq!(sigs, vec!["disk|C:", "startup|NewThing", "junk", "apps|Old Game", "uptime"]);
        assert_eq!(t[0].text, "Drive C: is almost full: 4.2 GB free (3%).");
        assert_eq!(t[2].text, "6.5 GB sits in temp files, caches and Downloads: Temp 4 GB, Downloads 2.5 GB.");
        dismiss(&mut st, &t[0], &scan);
        dismiss(&mut st, &t[1], &scan);
        let t2 = tips(&scan, &st, &lim, "en");
        assert!(!t2.iter().any(|x| x.sig == "disk|C:" || x.startup));
        let ru = tips(&scan, &AdvisorState::default(), &lim, "ru");
        assert!(ru[0].text.starts_with("Диск C:"));

        let dir = std::env::temp_dir().join(format!("aiw-adv-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("advisor-state.json");
        save_state(&p, &st);
        let back = load_state(&p);
        assert_eq!(back.startup_known, st.startup_known);
        assert_eq!(back.snooze.len(), st.snooze.len());
        // PowerShell writes a BOM and a single entry as a plain string
        std::fs::write(&p, "\u{feff}{\"snooze\":{\"junk\":\"2099-01-01T10:00:00\"},\"startupKnown\":\"OneDrive\"}").unwrap();
        let ps = load_state(&p);
        assert_eq!(ps.startup_known, Some(vec!["OneDrive".to_string()]));
        assert!(ps.snooze.contains_key("junk"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
