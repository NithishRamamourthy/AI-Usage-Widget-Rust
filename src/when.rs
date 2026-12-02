// "When" for reminders and tasks, as people write it, in all five languages:
//   18:30, tomorrow 10:00, +20m, in 2 hours, mon 9:00, через неделю 15:00,
//   demain 18h30, amanhã às 10, daqui a 20 min, 19.10 14:00, 19/10 14:00 (where dates
//   are written day first), 19.10.2026, 2026-10-19 14:00.
// A day without a time is 10:00; a time already gone today is tomorrow. None - not
// understood. Port of ConvertFrom-RemindWhen from clawd-usage-winwidget (MIT).

use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::Regex;

#[derive(Debug, PartialEq, Clone, Copy)]
enum Unit {
    Half,
    Min,
    Hour,
    Day,
    Week,
    Month,
}

fn read_offset(s: &str) -> Option<(i64, Unit)> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        Regex::new(
            r"^(\+|через |in |dans |daqui a |daqui |em |en |dentro de )?\s*(\d+|an?|une?|uma?|una)?\s*(m|min|mins|minutes?|minutos?|м|мин\w*|полчаса|meia hora|media hora|h|hours?|heures?|horas?|ч|час\w*|d|days?|jours?|d[ií]as?|д|дн\w*|день|w|weeks?|semaines?|semanas?|н|нед\w*|mo|months?|mois|m[eê]s|meses|мес\w*)$",
        )
        .unwrap()
    });
    let c = rx.captures(s)?;
    let num = c.get(2).map(|m| m.as_str()).unwrap_or("");
    let prefix = c.get(1).map(|m| m.as_str().trim()).unwrap_or("");
    let n: i64 = if !num.is_empty() && num.chars().all(|ch| ch.is_ascii_digit()) {
        num.parse().ok()?
    } else if ["через", "in", "dans", "daqui a", "daqui", "em", "en", "dentro de"].contains(&prefix) {
        1
    } else {
        return None;
    };
    let u = c.get(3)?.as_str();
    let unit = if ["полчаса", "meia hora", "media hora"].contains(&u) {
        Unit::Half
    } else if u.starts_with("mo") || u.starts_with("мес") || u.starts_with("mes") || u.starts_with("mês") {
        Unit::Month
    } else if u.starts_with('w') || u.starts_with('н') || u.starts_with("sem") {
        Unit::Week
    } else if u.starts_with('m') || u.starts_with('м') {
        Unit::Min
    } else if u.starts_with('h') || u.starts_with('ч') {
        Unit::Hour
    } else {
        Unit::Day
    };
    Some((n, unit))
}

fn at(date: NaiveDate, t: NaiveTime) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&NaiveDateTime::new(date, t)).earliest()
}

fn weekday_of(word: &str) -> Option<u32> {
    let short: &[(&str, u32)] = &[
        ("пн", 1), ("вт", 2), ("ср", 3), ("чт", 4), ("пт", 5), ("сб", 6), ("вс", 0),
        ("пон", 1), ("вто", 2), ("сре", 3), ("чет", 4), ("пят", 5), ("суб", 6), ("вос", 0),
        ("mon", 1), ("tue", 2), ("wed", 3), ("thu", 4), ("fri", 5), ("sat", 6), ("sun", 0),
        ("lun", 1), ("mar", 2), ("mer", 3), ("jeu", 4), ("ven", 5), ("sam", 6), ("dim", 0),
        ("mié", 3), ("mie", 3), ("jue", 4), ("vie", 5),
        ("seg", 1), ("ter", 2), ("qua", 3), ("qui", 4), ("sex", 5), ("sáb", 6), ("sab", 6), ("dom", 0),
    ];
    // Complete names only, never a prefix of unrelated text ("quinze minutes")
    let long: &[(&str, u32)] = &[
        ("monday", 1), ("tuesday", 2), ("wednesday", 3), ("thursday", 4), ("friday", 5), ("saturday", 6), ("sunday", 0),
        ("понедельник", 1), ("вторник", 2), ("среда", 3), ("среду", 3), ("четверг", 4),
        ("пятница", 5), ("пятницу", 5), ("суббота", 6), ("субботу", 6), ("воскресенье", 0),
        ("lundi", 1), ("mardi", 2), ("mercredi", 3), ("jeudi", 4), ("vendredi", 5), ("samedi", 6), ("dimanche", 0),
        ("segunda", 1), ("segunda-feira", 1), ("terça", 2), ("terca", 2), ("terça-feira", 2), ("terca-feira", 2),
        ("quarta", 3), ("quarta-feira", 3), ("quinta", 4), ("quinta-feira", 4), ("sexta", 5), ("sexta-feira", 5),
        ("lunes", 1), ("martes", 2), ("miércoles", 3), ("miercoles", 3), ("jueves", 4), ("viernes", 5),
        ("sábado", 6), ("sabado", 6), ("domingo", 0),
    ];
    short.iter().chain(long.iter()).find(|(k, _)| *k == word).map(|(_, d)| *d)
}

/// Parses `s` relative to `now`. `day_first_slash`: whether "19/10" means 19 October
/// (every language here except English).
pub fn parse_when_at(s: &str, now: DateTime<Local>, day_first_slash: bool) -> Option<DateTime<Local>> {
    static RX_WS: OnceLock<Regex> = OnceLock::new();
    static RX_TIME: OnceLock<Regex> = OnceLock::new();
    static RX_PREP: OnceLock<Regex> = OnceLock::new();
    static RX_ISO: OnceLock<Regex> = OnceLock::new();
    static RX_DM_DOT: OnceLock<Regex> = OnceLock::new();
    static RX_DM_ANY: OnceLock<Regex> = OnceLock::new();

    let s = RX_WS
        .get_or_init(|| Regex::new(r"\s+").unwrap())
        .replace_all(s.trim(), " ")
        .to_lowercase();
    if s.is_empty() {
        return None;
    }

    if let Some((n, unit)) = read_offset(&s) {
        match unit {
            Unit::Half => return Some(now + Duration::minutes(30 * n)),
            Unit::Min => return Some(now + Duration::minutes(n)),
            Unit::Hour => return Some(now + Duration::hours(n)),
            _ => {}
        }
    }

    // Optional time at the end: "... 9", "... 9:30", "... 9.30", "... 9h", "... 9h30"
    let rx_time = RX_TIME.get_or_init(|| {
        Regex::new(r"(?:^|\s)(?:в |at |à |às |as |a las |a la )?(\d{1,2})(?:[:.h](\d{2})|h)?$").unwrap()
    });
    let mut t: Option<NaiveTime> = None;
    let mut minutes_given = false;
    let mut rest = s.as_str();
    if let Some(c) = rx_time.captures(&s) {
        let h: u32 = c[1].parse().unwrap_or(99);
        let m: u32 = c.get(2).map(|m| m.as_str().parse().unwrap_or(99)).unwrap_or(0);
        if h < 24 {
            if let Some(nt) = NaiveTime::from_hms_opt(h, m, 0) {
                t = Some(nt);
                minutes_given = c.get(2).is_some();
                rest = s[..c.get(0).unwrap().start()].trim();
            }
        }
    }
    let today = now.date_naive();
    if rest.is_empty() {
        let nt = t.filter(|_| minutes_given)?; // a bare number is not a time
        let mut dt = at(today, nt)?;
        if dt <= now {
            dt = at(today + Duration::days(1), nt)?;
        }
        return Some(dt);
    }
    let t = t.unwrap_or_else(|| NaiveTime::from_hms_opt(10, 0, 0).unwrap());

    if let Some((n, unit)) = read_offset(rest) {
        match unit {
            Unit::Day => return at(today + Duration::days(n), t),
            Unit::Week => return at(today + Duration::days(7 * n), t),
            Unit::Month => return at(today.checked_add_months(Months::new(n.max(0) as u32))?, t),
            _ => {}
        }
    }
    if ["сегодня", "today", "aujourd'hui", "aujourd\u{2019}hui", "hoje", "hoy"].contains(&rest) {
        return at(today, t);
    }
    if ["завтра", "tomorrow", "demain", "amanhã", "amanha", "mañana", "manana"].contains(&rest) {
        return at(today + Duration::days(1), t);
    }
    if ["послезавтра", "après-demain", "depois de amanhã", "depois de amanha", "pasado mañana", "pasado manana"].contains(&rest) {
        return at(today + Duration::days(2), t);
    }

    let w = RX_PREP
        .get_or_init(|| {
            Regex::new(r"^(el pr[oó]ximo|pr[oó]ximo|este|el|в|во|on|le|na|no|nesta|neste|próxima|proxima|próximo|proximo) ").unwrap()
        })
        .replace(rest, "");
    let w = w.trim_end_matches('.');
    if let Some(day) = weekday_of(w) {
        let cur = now.weekday().num_days_from_sunday();
        let d = (day + 7 - cur) % 7;
        let mut dt = at(today + Duration::days(d as i64), t)?;
        if dt <= now {
            dt = at(today + Duration::days(d as i64 + 7), t)?;
        }
        return Some(dt);
    }

    // Day first: 19.10 always; 19/10 too where the language writes dates day first
    let rx_dm = if day_first_slash {
        RX_DM_ANY.get_or_init(|| Regex::new(r"^(\d{1,2})[./](\d{1,2})(?:[./](\d{2}|\d{4}))?$").unwrap())
    } else {
        RX_DM_DOT.get_or_init(|| Regex::new(r"^(\d{1,2})\.(\d{1,2})(?:\.(\d{2}|\d{4}))?$").unwrap())
    };
    if let Some(c) = rx_dm.captures(rest) {
        let year_given = c.get(3).is_some();
        let mut y: i32 = c.get(3).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(now.year());
        if y < 100 {
            y += 2000;
        }
        let d = NaiveDate::from_ymd_opt(y, c[2].parse().ok()?, c[1].parse().ok()?)?;
        let mut dt = at(d, t)?;
        if !year_given && dt <= now {
            dt = at(NaiveDate::from_ymd_opt(y + 1, d.month(), d.day())?, t)?;
        }
        return Some(dt);
    }
    let rx_iso = RX_ISO.get_or_init(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());
    if let Some(c) = rx_iso.captures(rest) {
        let d = NaiveDate::from_ymd_opt(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)?;
        return at(d, t);
    }
    None
}

/// One line typed in the Reminders box: the "when" may come first ("tomorrow 10 call
/// Alex") or last ("call Alex tomorrow 10"). The longest matching run of words wins.
/// Nothing understood: in an hour, with the whole line as the text.
pub fn split_when_and_text(input: &str, lang: &str, now: DateTime<Local>) -> (DateTime<Local>, String) {
    let words: Vec<&str> = input.split_whitespace().collect();
    let first_slash = lang != "en";
    let max = words.len().min(5);
    for n in (1..=max).rev() {
        let head = words[..n].join(" ");
        let body = words[n..].join(" ");
        if !body.is_empty() {
            if let Some(dt) = parse_when_at(&head, now, first_slash) {
                return (dt, body);
            }
        }
        let tail = words[words.len() - n..].join(" ");
        let body = words[..words.len() - n].join(" ");
        if !body.is_empty() {
            if let Some(dt) = parse_when_at(&tail, now, first_slash) {
                return (dt, body);
            }
        }
    }
    (now + Duration::hours(1), input.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Local> {
        // Wednesday 2 December 2026, 14:00
        Local.with_ymd_and_hms(2026, 12, 2, 14, 0, 0).unwrap()
    }
    fn p(s: &str) -> Option<String> {
        parse_when_at(s, now(), true).map(|d| d.format("%Y-%m-%d %H:%M").to_string())
    }

    #[test]
    fn offsets() {
        assert_eq!(p("+20m").as_deref(), Some("2026-12-02 14:20"));
        assert_eq!(p("in 2 hours").as_deref(), Some("2026-12-02 16:00"));
        assert_eq!(p("через полчаса").as_deref(), Some("2026-12-02 14:30"));
        assert_eq!(p("daqui a 20 min").as_deref(), Some("2026-12-02 14:20"));
        assert_eq!(p("in a week").as_deref(), Some("2026-12-09 10:00"));
        assert_eq!(p("через неделю 15:00").as_deref(), Some("2026-12-09 15:00"));
        assert_eq!(p("in 1 month").as_deref(), Some("2027-01-02 10:00"));
    }

    #[test]
    fn days_and_times() {
        assert_eq!(p("18:30").as_deref(), Some("2026-12-02 18:30"));
        assert_eq!(p("09:00").as_deref(), Some("2026-12-03 09:00")); // gone today -> tomorrow
        assert_eq!(p("10"), None); // a bare number is not a time
        assert_eq!(p("tomorrow 10").as_deref(), Some("2026-12-03 10:00"));
        assert_eq!(p("demain 18h30").as_deref(), Some("2026-12-03 18:30"));
        assert_eq!(p("amanhã às 10").as_deref(), Some("2026-12-03 10:00"));
        assert_eq!(p("pasado mañana").as_deref(), Some("2026-12-04 10:00"));
        assert_eq!(p("mon 9:00").as_deref(), Some("2026-12-07 09:00"));
        assert_eq!(p("wed 9:00").as_deref(), Some("2026-12-09 09:00")); // today's slot gone -> next week
        assert_eq!(p("el próximo viernes").as_deref(), Some("2026-12-04 10:00"));
        assert_eq!(p("quinze minutes"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(p("19.10 14:00").as_deref(), Some("2027-10-19 14:00"));
        assert_eq!(p("24/12").as_deref(), Some("2026-12-24 10:00"));
        assert_eq!(parse_when_at("12/24", now(), false), None); // English: only 19.10 is day first
        assert_eq!(p("19.10.2026").as_deref(), Some("2026-10-19 10:00"));
        assert_eq!(p("2026-12-25 08:15").as_deref(), Some("2026-12-25 08:15"));
        assert_eq!(p("31.02"), None);
    }

    #[test]
    fn reminder_line() {
        let (dt, body) = split_when_and_text("tomorrow 10 call Alex", "en", now());
        assert_eq!((dt.format("%d %H:%M").to_string(), body.as_str()), ("03 10:00".into(), "call Alex"));
        let (dt, body) = split_when_and_text("Call Alex in 2 hours", "en", now());
        assert_eq!((dt.format("%d %H:%M").to_string(), body.as_str()), ("02 16:00".into(), "Call Alex"));
        let (dt, body) = split_when_and_text("+30m stretch", "en", now());
        assert_eq!((dt.format("%H:%M").to_string(), body.as_str()), ("14:30".into(), "stretch"));
        let (dt, body) = split_when_and_text("buy milk", "en", now());
        assert_eq!((dt.format("%H:%M").to_string(), body.as_str()), ("15:00".into(), "buy milk"));
    }
}
