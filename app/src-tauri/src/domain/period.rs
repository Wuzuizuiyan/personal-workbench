//! 周期工具：period_key 与日期区间互转。
//! day: "2026-10-10" · week: "2026-W41"（ISO 8601，周一起） · month: "2026-10"
//! quarter: "2026-Q4"（自然季，Q1 = 1/1–3/31） · year: "2026"（1/1–12/31）

use anyhow::anyhow;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};

pub const DAY: &str = "day";
pub const WEEK: &str = "week";
pub const MONTH: &str = "month";
pub const QUARTER: &str = "quarter";
pub const YEAR: &str = "year";

/// 解析并强制规范形 `YYYY-MM-DD`（补零）：chrono 的 %m/%d 宽松接受 `2026-1-5`，
/// 而全库日期区间比较、ORDER BY date、分组键都依赖补零字符串序——非规范形一旦入库
/// 即静默错位（评审 中#3）。调用方校验后存原始字符串，故在入口直接拒绝。
/// 规范形只在四位年域（1..=9999）判定：%Y 对超大年输出 `+262142` 带号形，
/// 而 C3 边界测试用 MAX_YEAR 年的 key 属合法输入，不得以规范形误拒。
pub fn parse_date(s: &str) -> anyhow::Result<NaiveDate> {
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|e| super::validation(format!("无效日期 '{s}': {e}")))?;
    if (1..=9999).contains(&d.year()) && d.format("%Y-%m-%d").to_string() != s {
        return Err(super::validation(format!("无效日期 '{s}'（期望 YYYY-MM-DD 补零格式）")));
    }
    Ok(d)
}

fn end_of_day(date: NaiveDate) -> anyhow::Result<DateTime<Local>> {
    let next = date + Duration::days(1);
    Ok(Local
        .from_local_datetime(&next.and_hms_opt(0, 0, 0).unwrap())
        .single()
        .ok_or_else(|| anyhow!("本地时间换算失败"))?
        - Duration::seconds(1))
}

fn start_of_day(date: NaiveDate) -> anyhow::Result<DateTime<Local>> {
    Local
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
        .single()
        .ok_or_else(|| anyhow!("本地时间换算失败"))
}

pub fn fmt_ts(dt: DateTime<Local>) -> String {
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// period_key → 闭区间 [from, to]（含边界的时间戳）
pub fn period_range(period_type: &str, period_key: &str) -> anyhow::Result<(String, String)> {
    match period_type {
        DAY => {
            let d = parse_date(period_key)?;
            Ok((fmt_ts(start_of_day(d)?), fmt_ts(end_of_day(d)?)))
        }
        WEEK => {
            let (from, to) = week_dates(period_key)?;
            Ok((fmt_ts(start_of_day(from)?), fmt_ts(end_of_day(to)?)))
        }
        MONTH => {
            let (from, to) = month_dates(period_key)?;
            Ok((fmt_ts(start_of_day(from)?), fmt_ts(end_of_day(to)?)))
        }
        QUARTER => {
            let (from, to) = quarter_dates(period_key)?;
            Ok((fmt_ts(start_of_day(from)?), fmt_ts(end_of_day(to)?)))
        }
        YEAR => {
            let (from, to) = year_dates(period_key)?;
            Ok((fmt_ts(start_of_day(from)?), fmt_ts(end_of_day(to)?)))
        }
        other => return Err(super::validation(format!("未知 period_type: {other}"))),
    }
}

/// period_key → 日期闭区间（NaiveDate）
pub fn period_date_range(
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<(NaiveDate, NaiveDate)> {
    match period_type {
        DAY => {
            let d = parse_date(period_key)?;
            Ok((d, d))
        }
        WEEK => week_dates(period_key),
        MONTH => month_dates(period_key),
        QUARTER => quarter_dates(period_key),
        YEAR => year_dates(period_key),
        other => return Err(super::validation(format!("未知 period_type: {other}"))),
    }
}

/// "2026-W41" → (周一, 周日)
pub fn week_dates(key: &str) -> anyhow::Result<(NaiveDate, NaiveDate)> {
    let (y, w) = key
        .split_once("-W")
        .ok_or_else(|| super::validation(format!("无效周 key: {key}（期望形如 2026-W41）")))?;
    let year: i32 = y.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    let week: u32 = w.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    if !(1..=53).contains(&week) {
        return Err(super::validation(format!("无效周数: {week}")));
    }
    let monday = NaiveDate::from_isoywd_opt(year, week, chrono::Weekday::Mon)
        .ok_or_else(|| super::validation(format!("该年不存在第 {week} 周: {key}")))?;
    // 规范形校验（评审 中#3）：key 是库存储与分组键，`2026-W1` 这类非补零形必须拒绝；
    // 仅四位年域判定——超大年 %Y 出 `+262142` 带号形，C3 边界 key（如 262142-W01）合法
    if (1..=9999).contains(&year) && key_of(WEEK, monday)? != key {
        return Err(super::validation(format!("无效周 key: {key}（期望补零规范形，如 2026-W01）")));
    }
    Ok((monday, monday + Duration::days(6)))
}

/// "2026-10" → (1日, 月末)
pub fn month_dates(key: &str) -> anyhow::Result<(NaiveDate, NaiveDate)> {
    let (y, m) = key
        .split_once('-')
        .ok_or_else(|| super::validation(format!("无效月 key: {key}")))?;
    let year: i32 = y.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    let month: u32 = m.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    let first = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| super::validation(format!("无效月份: {key}")))?;
    // 规范形校验（评审 中#3）：拒 `2026-1` 这类非补零形（%Y 同步拦住 `26-01` 短年）；
    // 仅四位年域判定——超大年 %Y 出 `+262142` 带号形，C3 边界 key（如 262142-11）合法
    if (1..=9999).contains(&year) && first.format("%Y-%m").to_string() != key {
        return Err(super::validation(format!("无效月 key: {key}（期望补零规范形 YYYY-MM）")));
    }
    let last = month_last_day(year, month)
        .ok_or_else(|| super::validation(format!("无效月份: {key}（月末超出可表示范围）")))?;
    Ok((first, last))
}

/// 某年某月最后一天（month 由调用方保证 1..=12）。C3：不 unwrap——chrono 的
/// MAX_YEAR(262142) 12 月没有可表示的「下月 1 日」，None 收敛为校验类错误
/// （MCP `read_report` 入口曾在此 panic）。
fn month_last_day(year: i32, month: u32) -> Option<NaiveDate> {
    let (y, m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).map(|next| next - Duration::days(1))
}

/// "2026-Q4" → (季初, 季末)；自然季 Q1 = 1/1–3/31 … Q4 = 10/1–12/31
pub fn quarter_dates(key: &str) -> anyhow::Result<(NaiveDate, NaiveDate)> {
    let (y, q) = key
        .split_once("-Q")
        .ok_or_else(|| super::validation(format!("无效季度 key: {key}（期望形如 2026-Q4）")))?;
    let year: i32 = y.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    let quarter: u32 = q.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    if !(1..=4).contains(&quarter) {
        return Err(super::validation(format!("无效季度数: {quarter}")));
    }
    let first_month = (quarter - 1) * 3 + 1;
    let first = NaiveDate::from_ymd_opt(year, first_month, 1)
        .ok_or_else(|| super::validation(format!("无效季度 key: {key}")))?;
    // 规范形校验（评审 中#3）：拒 `2026-Q04` 补零冗余与 `26-Q4` 短年；
    // 仅四位年域判定——超大年 %Y 出带号形，C3 边界 key（262142-Q4）合法
    if (1..=9999).contains(&year) && format!("{}-Q{}", first.format("%Y"), quarter) != key {
        return Err(super::validation(format!("无效季度 key: {key}（期望规范形 YYYY-Qn）")));
    }
    let last = month_last_day(year, first_month + 2)
        .ok_or_else(|| super::validation(format!("无效季度 key: {key}（季末超出可表示范围）")))?;
    Ok((first, last))
}

/// "2026" → (1/1, 12/31)；闰年 2/29 自然落在区间内
pub fn year_dates(key: &str) -> anyhow::Result<(NaiveDate, NaiveDate)> {
    let year: i32 = key.parse().map_err(|e: std::num::ParseIntError| super::validation(e.to_string()))?;
    let first = NaiveDate::from_ymd_opt(year, 1, 1)
        .ok_or_else(|| super::validation(format!("无效年 key: {key}（期望形如 2026）")))?;
    // 规范形校验（评审 中#3）：i32 解析宽松接受 `26`/`+2026`，%Y 回写比对拦住；
    // 仅四位年域判定——超大年 %Y 出带号形，C3 边界 key（262142）合法
    if (1..=9999).contains(&year) && first.format("%Y").to_string() != key {
        return Err(super::validation(format!("无效年 key: {key}（期望规范形 YYYY）")));
    }
    let last = month_last_day(year, 12)
        .ok_or_else(|| super::validation(format!("无效年 key: {key}（年末超出可表示范围）")))?;
    Ok((first, last))
}

/// 日期 → 各周期 key
pub fn key_of(period_type: &str, date: NaiveDate) -> anyhow::Result<String> {
    match period_type {
        DAY => Ok(date.format("%Y-%m-%d").to_string()),
        WEEK => {
            let iso = date.iso_week();
            Ok(format!("{}-W{:02}", iso.year(), iso.week()))
        }
        MONTH => Ok(date.format("%Y-%m").to_string()),
        QUARTER => Ok(format!("{}-Q{}", date.year(), date.quarter())),
        YEAR => Ok(date.format("%Y").to_string()),
        other => return Err(super::validation(format!("未知 period_type: {other}"))),
    }
}

/// 前一周期的 key（周/月/季/年报环比用）；日报不支持
pub fn prev_key(period_type: &str, period_key: &str) -> anyhow::Result<Option<String>> {
    match period_type {
        DAY => Ok(None),
        WEEK => {
            let (monday, _) = week_dates(period_key)?;
            let prev = monday - Duration::days(7);
            let iso = prev.iso_week();
            Ok(Some(format!("{}-W{:02}", iso.year(), iso.week())))
        }
        MONTH => {
            let (first, _) = month_dates(period_key)?;
            let prev_last = first - Duration::days(1);
            Ok(Some(prev_last.format("%Y-%m").to_string()))
        }
        QUARTER => {
            let (first, _) = quarter_dates(period_key)?;
            let prev_last = first - Duration::days(1);
            Ok(Some(format!("{}-Q{}", prev_last.year(), prev_last.quarter())))
        }
        YEAR => {
            let (first, _) = year_dates(period_key)?;
            let prev_last = first - Duration::days(1);
            Ok(Some(prev_last.format("%Y").to_string()))
        }
        other => return Err(super::validation(format!("未知 period_type: {other}"))),
    }
}

pub fn valid_period_type(s: &str) -> bool {
    matches!(s, DAY | WEEK | MONTH | QUARTER | YEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn week_key_roundtrip() {
        // 2026-10-10 是周六，属 ISO 2026-W41
        let d = parse_date("2026-10-10").unwrap();
        assert_eq!(key_of(WEEK, d).unwrap(), "2026-W41");
        let (mon, sun) = week_dates("2026-W41").unwrap();
        assert_eq!(mon, parse_date("2026-10-05").unwrap());
        assert_eq!(sun, parse_date("2026-10-11").unwrap());
    }

    #[test]
    fn week_cross_year_boundary() {
        // 2026-01-01 是周四 → 2025-12-29 周一属于 2026-W01（ISO 周按周四定年）
        let d = parse_date("2025-12-29").unwrap();
        assert_eq!(key_of(WEEK, d).unwrap(), "2026-W01");
        // 2026-12-31 周四 → 该周周四落在 2026 年 → 2026-W53
        let d2 = parse_date("2026-12-31").unwrap();
        assert_eq!(key_of(WEEK, d2).unwrap(), "2026-W53");
        // 2027-01-01 周五 → 与 2026-12-31 同周 → 2026-W53
        let d3 = parse_date("2027-01-01").unwrap();
        assert_eq!(key_of(WEEK, d3).unwrap(), "2026-W53");
    }

    #[test]
    fn month_range_leap() {
        let (f, l) = month_dates("2024-02").unwrap();
        assert_eq!(f, parse_date("2024-02-01").unwrap());
        assert_eq!(l, parse_date("2024-02-29").unwrap());
    }

    #[test]
    fn quarter_key_roundtrip() {
        // 2026-10-10 属 2026-Q4
        assert_eq!(key_of(QUARTER, parse_date("2026-10-10").unwrap()).unwrap(), "2026-Q4");
        let (f, l) = quarter_dates("2026-Q4").unwrap();
        assert_eq!(f, parse_date("2026-10-01").unwrap());
        assert_eq!(l, parse_date("2026-12-31").unwrap());
        // 季末边界：3/31 仍属 Q1，4/1 起 Q2
        assert_eq!(key_of(QUARTER, parse_date("2026-03-31").unwrap()).unwrap(), "2026-Q1");
        assert_eq!(key_of(QUARTER, parse_date("2026-04-01").unwrap()).unwrap(), "2026-Q2");
        assert_eq!(quarter_dates("2026-Q1").unwrap().1, parse_date("2026-03-31").unwrap());
        assert_eq!(quarter_dates("2026-Q2").unwrap().0, parse_date("2026-04-01").unwrap());
    }

    #[test]
    fn quarter_cross_year_boundary() {
        // 1/1 → 该年 Q1；12/31 → 该年 Q4
        assert_eq!(key_of(QUARTER, parse_date("2026-01-01").unwrap()).unwrap(), "2026-Q1");
        assert_eq!(key_of(QUARTER, parse_date("2026-12-31").unwrap()).unwrap(), "2026-Q4");
        assert_eq!(prev_key(QUARTER, "2026-Q1").unwrap().as_deref(), Some("2025-Q4"));
        assert_eq!(prev_key(QUARTER, "2026-Q4").unwrap().as_deref(), Some("2026-Q3"));
        // 季跨年但相邻两季日期接续无缝
        let (_, q4_end) = quarter_dates("2025-Q4").unwrap();
        let (q1_start, _) = quarter_dates("2026-Q1").unwrap();
        assert_eq!(q1_start - Duration::days(1), q4_end);
    }

    #[test]
    fn year_key_roundtrip_leap() {
        assert_eq!(key_of(YEAR, parse_date("2026-10-10").unwrap()).unwrap(), "2026");
        let (f, l) = year_dates("2026").unwrap();
        assert_eq!(f, parse_date("2026-01-01").unwrap());
        assert_eq!(l, parse_date("2026-12-31").unwrap());
        // 闰年：2/29 落在年内区间
        let (lf, ll) = year_dates("2024").unwrap();
        assert_eq!(lf, parse_date("2024-01-01").unwrap());
        assert_eq!(ll, parse_date("2024-12-31").unwrap());
        let leap = parse_date("2024-02-29").unwrap();
        assert!(lf <= leap && leap <= ll);
        assert_eq!(key_of(YEAR, leap).unwrap(), "2024");
        // 闰日也落在 2024-Q1 区间
        let (qf, ql) = quarter_dates("2024-Q1").unwrap();
        assert!(qf <= leap && leap <= ql);
        // 年长：闰年 366 天 / 平年 365 天（闭区间差 = 天数 - 1）
        assert_eq!((ll - lf).num_days(), 365);
        assert_eq!((l - f).num_days(), 364);
    }

    #[test]
    fn quarter_year_period_ranges() {
        let (from, to) = period_range(QUARTER, "2026-Q4").unwrap();
        assert_eq!(from, "2026-10-01 00:00:00");
        assert_eq!(to, "2026-12-31 23:59:59");
        let (from, to) = period_range(YEAR, "2024").unwrap();
        assert_eq!(from, "2024-01-01 00:00:00");
        assert_eq!(to, "2024-12-31 23:59:59");
        let (f, l) = period_date_range(QUARTER, "2026-Q1").unwrap();
        assert_eq!((f, l), (parse_date("2026-01-01").unwrap(), parse_date("2026-03-31").unwrap()));
        let (f, l) = period_date_range(YEAR, "2026").unwrap();
        assert_eq!((f, l), (parse_date("2026-01-01").unwrap(), parse_date("2026-12-31").unwrap()));
        assert!(valid_period_type(QUARTER) && valid_period_type(YEAR));
        assert!(!valid_period_type("decade"));
    }

    #[test]
    fn prev_keys() {
        assert_eq!(prev_key(WEEK, "2026-W01").unwrap().as_deref(), Some("2025-W52"));
        assert_eq!(prev_key(MONTH, "2026-01").unwrap().as_deref(), Some("2025-12"));
        assert_eq!(prev_key(MONTH, "2026-10").unwrap().as_deref(), Some("2026-09"));
        assert_eq!(prev_key(YEAR, "2026").unwrap().as_deref(), Some("2025"));
        assert_eq!(prev_key(YEAR, "2024").unwrap().as_deref(), Some("2023"));
        assert!(prev_key(DAY, "2026-10-10").unwrap().is_none());
    }

    #[test]
    fn invalid_keys_rejected() {
        assert!(week_dates("2026-W54").is_err());
        assert!(week_dates("2026-41").is_err());
        assert!(month_dates("2026-13").is_err());
        assert!(parse_date("2026-13-01").is_err());
        assert!(quarter_dates("2026-Q5").is_err());
        assert!(quarter_dates("2026-Q0").is_err());
        assert!(quarter_dates("2026-4").is_err());
        assert!(year_dates("2026-13").is_err());
        assert!(year_dates("2026-10").is_err());
        assert!(year_dates("2026-Q4").is_err());
        assert!(period_range("decade", "2026").is_err());
    }

    /// 评审 中#3：非规范形（非补零 / 短年 / 冗余补零）入口即拒——它们一旦入库，
    /// 与补零规范形的字符串比较结果是错的（排序/分组静默错位），且校验后存原始
    /// 字符串的调用方无法自行修正
    #[test]
    fn non_canonical_forms_rejected() {
        assert!(parse_date("2026-1-5").is_err(), "非补零日期");
        assert!(parse_date("2026-01-05").is_ok(), "补零规范形照常通过");
        assert!(week_dates("2026-W1").is_err(), "非补零周");
        assert!(week_dates("2026-W01").is_ok());
        assert!(month_dates("2026-1").is_err(), "非补零月");
        assert!(month_dates("2026-01").is_ok());
        assert!(quarter_dates("2026-Q04").is_err(), "冗余补零季度");
        assert!(quarter_dates("26-Q4").is_err(), "短年季度");
        assert!(quarter_dates("2026-Q4").is_ok());
        assert!(year_dates("26").is_err(), "短年");
        assert!(year_dates("+2026").is_err(), "i32 解析宽松的 + 前缀");
        assert!(year_dates("2026").is_ok());
        // 入口覆盖：period_range / period_date_range / prev_key 全部经上述函数收敛
        assert!(period_range(DAY, "2026-1-5").is_err());
        assert!(period_date_range(WEEK, "2026-W1").is_err());
        assert!(prev_key(MONTH, "2026-1").is_err());
    }

    /// C3：chrono MAX_YEAR(262142) 的 12 月没有可表示的「下月 1 日」——月末计算不得
    /// unwrap panic，收敛为校验类错误（MCP read_report 入口可直达）
    #[test]
    fn max_year_boundary_errors_not_panics() {
        // 12 月的月末不可表示：月 / 季 / 年三条路径都给出校验类错误
        for e in [
            month_dates("262142-12").unwrap_err(),
            quarter_dates("262142-Q4").unwrap_err(),
            year_dates("262142").unwrap_err(),
            period_range(MONTH, "262142-12").unwrap_err(),
        ] {
            assert!(
                e.downcast_ref::<super::super::ValidationError>().is_some(),
                "应为校验类错误（MCP -32602）: {e}"
            );
        }
        // 边界只落在 12 月：同年前一个月照常工作
        let (f, l) = month_dates("262142-11").unwrap();
        assert_eq!(f, NaiveDate::from_ymd_opt(262142, 11, 1).unwrap());
        assert_eq!(l, NaiveDate::from_ymd_opt(262142, 11, 30).unwrap());
    }
}
