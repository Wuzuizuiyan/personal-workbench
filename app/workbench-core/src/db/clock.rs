use chrono::{DateTime, Local, NaiveDateTime, Utc};

/// A host selects its business clock explicitly. There is no process-wide
/// default, OS detection or feature flag shared by different clients.
#[derive(Clone, Copy, Debug)]
pub enum Clock {
    Local,
    UtcPlusEight,
}

impl Clock {
    pub fn at(self, instant: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Self::Local => instant.with_timezone(&Local).naive_local(),
            Self::UtcPlusEight => instant.naive_utc() + chrono::Duration::hours(8),
        }
    }

    pub fn now(self) -> NaiveDateTime {
        self.at(Utc::now())
    }

    pub fn today(self) -> String {
        self.now().format("%Y-%m-%d").to_string()
    }

    pub fn now_ts(self) -> String {
        self.now().format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 完成时间无歧义规范化（R6 / V7）：只接受能唯一确定年月日的写法，歧义或自然语言一律 `None`
/// （不猜测）。返回规范形 `YYYY-MM-DD HH:MM:SS`；仅日期补 `12:00:00`（沿用 C2 回填口径）。
///
/// 接受：`YYYY-MM-DD` / `YYYY-M-D`（以及 `/`、`.`、`YYYY年M月D日` 分隔）、可带
/// ` HH:MM`、` HH:MM:SS`、`THH:MM`、`THH:MM:SS`；`YYYYMMDD` 八位紧凑日期。
/// 拒绝：`MM/DD/YYYY`、`DD/MM/YYYY`（月日顺序歧义）、时区偏移 / `Z`、带多余文本或小数秒。
/// GUI 命令与 MCP 工具共用本函数（唯一解析点），历史迁移也复用同一口径。
pub fn normalize_timestamp(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (date_part, time_part) = if let Some((d, t)) = s.split_once('T') {
        (d, Some(t))
    } else if let Some(idx) = s.find(char::is_whitespace) {
        (s[..idx].trim_end(), Some(s[idx..].trim()))
    } else {
        (s, None)
    };
    let date = parse_date_loose(date_part)?;
    let (h, m, sec) = match time_part {
        None => (12, 0, 0),
        Some(t) => parse_time_loose(t)?,
    };
    Some(format!(
        "{} {:02}:{:02}:{:02}",
        date.format("%Y-%m-%d"),
        h,
        m,
        sec
    ))
}

fn parse_date_loose(s: &str) -> Option<chrono::NaiveDate> {
    let s = s.trim();
    let parts: Vec<&str> = if s.contains('年') || s.contains('月') || s.contains('日') {
        let rest = s.strip_suffix('日')?;
        let (y, rest) = rest.split_once('年')?;
        let (m, d) = rest.split_once('月')?;
        vec![y, m, d]
    } else if let Some(sep) = ['-', '/', '.'].into_iter().find(|c| s.contains(*c)) {
        s.split(sep).collect()
    } else if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        vec![&s[..4], &s[4..6], &s[6..]]
    } else {
        return None;
    };
    if parts.len() != 3 || parts[0].len() != 4 {
        return None;
    }
    let num = |p: &str, max_len: usize| -> Option<u32> {
        if p.is_empty() || p.len() > max_len || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        p.parse::<u32>().ok()
    };
    let y = num(parts[0], 4)? as i32;
    let m = num(parts[1], 2)?;
    let d = num(parts[2], 2)?;
    chrono::NaiveDate::from_ymd_opt(y, m, d)
}

fn parse_time_loose(s: &str) -> Option<(u32, u32, u32)> {
    // 不接收小数秒 / 时区后缀：只允许纯数字冒号分段
    let parts: Vec<&str> = s.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let num = |p: &str| -> Option<u32> {
        if p.is_empty() || p.len() > 2 || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        p.parse::<u32>().ok()
    };
    let h = num(parts[0])?;
    let m = num(parts[1])?;
    let sec = if parts.len() == 3 { num(parts[2])? } else { 0 };
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    Some((h, m, sec))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn host_clocks_can_share_a_process_across_midnight() {
        for (hour, expected) in [(15, "2026-12-31 23:00:00"), (16, "2027-01-01 00:00:00")] {
            let utc = Utc.with_ymd_and_hms(2026, 12, 31, hour, 0, 0).unwrap();
            let server = Clock::UtcPlusEight.at(utc);
            assert_eq!(server.to_string(), expected);
            assert_eq!(
                Clock::Local.at(utc),
                utc.with_timezone(&Local).naive_local()
            );
            assert_eq!(Clock::UtcPlusEight.at(utc), server);
        }
    }
}
