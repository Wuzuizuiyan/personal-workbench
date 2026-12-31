//! settings 键治理（评审 低#6）：settings 表的唯一领域入口——键注册表 + 校验器 +
//! 命令层写白名单。此前 get_setting/set_setting 裸 SQL 绕过领域层、无键白名单
//! （一旦暴露到 MCP 面即等于任意配置写入），且各键散落各模块各查各的。
//!
//! - 读：`get` 不卡白名单（读未知键只返回 None，无害）；各读点的默认值处理保留原位。
//! - 写：`set` 只收注册表内的用户键；`internal` 键（seed_version/demo_seeded 等
//!   内部标记）只能经 `set_internal`（seed.rs 等内部写入方），命令层不可达。
//! - 校验器口径宽松、只挡明显非法值（UI 侧各有自己的输入约束）。
//! - 新增键先登记注册表再使用；data-model.md §2.7 的已用键清单以本注册表为准。

use rusqlite::Connection;

/// 键规格：`default` 仅作文档（读点各自兜默认，不经注册表取）；
/// `internal` = 内部标记键，命令层 `set` 拒绝写入。
struct SettingSpec {
    key: &'static str,
    default: &'static str,
    internal: bool,
    validate: fn(&str) -> bool,
}

fn any(_: &str) -> bool {
    true
}
fn is_style(v: &str) -> bool {
    matches!(v, "spectrum" | "press")
}
fn is_theme(v: &str) -> bool {
    matches!(v, "auto" | "light" | "dark")
}
fn is_hour(v: &str) -> bool {
    v.parse::<u32>().map(|h| h <= 23).unwrap_or(false)
}
fn is_pano_mode(v: &str) -> bool {
    matches!(v, "flow" | "gantt" | "macro")
}
/// 截止密度窗口：仅 14 / 30 两档
fn is_pano_dd_days(v: &str) -> bool {
    matches!(v, "14" | "30")
}
/// 宏观视图窗口（设计约定 Q1，设计稿 milestone-macro-view.md §4.6）：12 / 24 / 全部（all）三档
fn is_pano_macro_months(v: &str) -> bool {
    matches!(v, "12" | "24" | "all")
}
fn is_pano_days(v: &str) -> bool {
    v.parse::<i64>().map(|d| (1..=90).contains(&d)).unwrap_or(false)
}
fn is_switch(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "1" | "true" | "false")
}
/// agent.default_repo：空串 = 清除（回落 exe 探测）；非空必须是已存在的目录
fn is_dir_or_empty(v: &str) -> bool {
    v.trim().is_empty() || std::path::Path::new(v.trim()).is_dir()
}

/// 键注册表（已用键的唯一事实源；data-model.md §2.7 同步人类可读清单）
const REGISTRY: &[SettingSpec] = &[
    SettingSpec { key: "ui.style", default: "press", internal: false, validate: is_style },
    SettingSpec { key: "ui.minimize_to_tray", default: "0", internal: true, validate: is_switch },
    SettingSpec { key: "update.auto_check", default: "true", internal: false, validate: is_switch },
    SettingSpec { key: "update.last_checked_at", default: "", internal: true, validate: any },
    SettingSpec { key: "update.etag", default: "", internal: true, validate: any },
    SettingSpec { key: "update.cached_result", default: "", internal: true, validate: any },
    SettingSpec { key: "theme", default: "auto", internal: false, validate: is_theme },
    SettingSpec { key: "overdue_hour", default: "21", internal: false, validate: is_hour },
    SettingSpec { key: "export_dir", default: "", internal: false, validate: any },
    SettingSpec { key: "skills.dir", default: "", internal: false, validate: any },
    SettingSpec { key: "plugins.dir", default: "", internal: false, validate: any },
    SettingSpec { key: "backup.enabled", default: "1", internal: false, validate: is_switch },
    SettingSpec { key: "ui.current_project", default: "", internal: false, validate: any },
    SettingSpec { key: "pano_stream_days", default: "7", internal: false, validate: is_pano_days },
    SettingSpec { key: "pano_mode", default: "flow", internal: false, validate: is_pano_mode },
    SettingSpec { key: "pano_dd_days", default: "14", internal: false, validate: is_pano_dd_days },
    SettingSpec { key: "pano_macro_months", default: "12", internal: false, validate: is_pano_macro_months },
    SettingSpec { key: "seed_version", default: "", internal: true, validate: any },
    SettingSpec { key: "demo_seeded", default: "", internal: true, validate: any },
    SettingSpec { key: "agent.default_repo", default: "", internal: false, validate: is_dir_or_empty },
    // 主窗口状态（2026-10-21）：仅 main 窗口；JSON 由 `parse_window_state` 校验后读写。
    // internal = 命令层不可写（只由 GUI 启动/隐藏/退出钩子经 set_internal 持久化）。
    SettingSpec { key: WINDOW_STATE_KEY, default: "", internal: true, validate: any },
    // V7 迁移留痕（无法无歧义解析的 done_at 原值 + todo_id）；internal，只由迁移写入。
    SettingSpec { key: "migration.v7_report", default: "", internal: true, validate: any },
];

/// 主窗口状态键（data-model.md §2.7）：仅 main 窗口，chat 与会话折叠态不在此持久化。
pub const WINDOW_STATE_KEY: &str = "window.main_state";
/// 主窗口最小**逻辑**尺寸（与 tauri.conf.json 的 minWidth/minHeight 同语义；物理值 = × scale）。
/// 小屏 / 高 DPI 下工作区不足时，恢复阶段只临时下调有效 min_size，不改这里与 tauri.conf。
pub const WINDOW_MIN_WIDTH: u32 = 900;
pub const WINDOW_MIN_HEIGHT: u32 = 600;
const WINDOW_MAX_SIDE: u32 = 10_000;
const WINDOW_MAX_FRAME: u32 = 1_000;
/// 主窗口物理矩形：`x/y` = **外框左上角**（outer_position），`width/height` = **客户区**
/// （inner_size），`frame_width/height` = 外框减客户区（标题栏/边框），供夹取工作区时把外框
/// 一起算进去（不能只把客户区夹到屏宽）。`scale_factor` = 保存时 DPI，用于 DPI 变化时保持
/// 同一逻辑尺寸。旧 JSON 缺 frame（0）时由恢复侧用当前窗口边距补。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub frame_width: u32,
    #[serde(default)]
    pub frame_height: u32,
    #[serde(default = "default_scale_factor")]
    pub scale_factor: f64,
}

impl WindowRect {
    pub fn outer_width(&self) -> u32 {
        self.width.saturating_add(self.frame_width)
    }
    pub fn outer_height(&self) -> u32 {
        self.height.saturating_add(self.frame_height)
    }
}

fn default_scale_factor() -> f64 {
    1.0
}

/// 解析并校验持久化的窗口状态：非法 JSON / 越界尺寸 / 非法边距或 DPI → None（回落默认配置）。
/// **不**按 900×600 拒绝保存值——小屏上实际客户区可能小于逻辑最小值，恢复时再按工作区夹取。
pub fn parse_window_state(raw: &str) -> Option<WindowRect> {
    let r: WindowRect = serde_json::from_str(raw).ok()?;
    if r.width == 0
        || r.height == 0
        || r.width > WINDOW_MAX_SIDE
        || r.height > WINDOW_MAX_SIDE
        || r.frame_width > WINDOW_MAX_FRAME
        || r.frame_height > WINDOW_MAX_FRAME
        || !r.scale_factor.is_finite()
        || !(0.5..=5.0).contains(&r.scale_factor)
    {
        return None;
    }
    Some(r)
}

pub fn serialize_window_state(rect: &WindowRect) -> String {
    serde_json::to_string(rect).unwrap_or_default()
}

/// 多屏离屏 / 工作区纠正（纯函数）：monitors = **工作区** `(x, y, width, height, scale_factor)`
/// 物理矩形列表（任务栏已由 `Monitor::work_area` 扣除），**调用方须把主屏排第一**
/// （`available_monitors` 的首个不保证主屏）。
/// - 与外框矩形有交集：收进**交集最大**的工作区；DPI 变化时按保存比例换算客户区与边距；
/// - 完全离屏：在首选主屏工作区居中；
/// - 无显示器信息：原样返回（不臆造坐标）；
/// - 有效最小尺寸 = min(逻辑 900×600 × 目标 DPI, 工作区)；小屏时临时允许小于 900×600。
pub fn correct_window_rect(rect: WindowRect, monitors: &[(i32, i32, u32, u32, f64)]) -> WindowRect {
    let usable: Vec<(i32, i32, u32, u32, f64)> = monitors
        .iter()
        .copied()
        .filter(|(_, _, w, h, _)| *w > 0 && *h > 0)
        .collect();
    if usable.is_empty() {
        return rect;
    }
    let area = |(mx, my, mw, mh, _): (i32, i32, u32, u32, f64)| -> i64 {
        let x1 = rect.x.max(mx) as i64;
        let y1 = rect.y.max(my) as i64;
        let x2 = (rect.x as i64 + rect.outer_width() as i64).min(mx as i64 + mw as i64);
        let y2 = (rect.y as i64 + rect.outer_height() as i64).min(my as i64 + mh as i64);
        (x2 - x1).max(0) * (y2 - y1).max(0)
    };
    let best = usable
        .iter()
        .copied()
        .max_by_key(|m| area(*m))
        .expect("usable 非空");
    let (mx, my, mw, mh, target_scale) = if area(best) > 0 {
        best
    } else {
        usable[0]
    };
    let target_scale = if target_scale.is_finite() && target_scale > 0.0 {
        target_scale
    } else {
        1.0
    };
    let saved_scale = if rect.scale_factor.is_finite() && rect.scale_factor > 0.0 {
        rect.scale_factor
    } else {
        target_scale
    };
    let factor = target_scale / saved_scale;
    let frame_w = ((rect.frame_width as f64 * factor).round() as u32).min(WINDOW_MAX_FRAME);
    let frame_h = ((rect.frame_height as f64 * factor).round() as u32).min(WINDOW_MAX_FRAME);
    let desired_inner_w = ((rect.width as f64 * factor).round() as u32).max(1);
    let desired_inner_h = ((rect.height as f64 * factor).round() as u32).max(1);

    // 以**外框**夹取工作区；有效最小尺寸按目标 DPI 换算，且不超出工作区。
    let min_outer_w = ((WINDOW_MIN_WIDTH as f64 * target_scale).round() as u32).min(mw);
    let min_outer_h = ((WINDOW_MIN_HEIGHT as f64 * target_scale).round() as u32).min(mh);
    let min_outer_w = min_outer_w.max(frame_w.saturating_add(1).min(mw));
    let min_outer_h = min_outer_h.max(frame_h.saturating_add(1).min(mh));
    let outer_w = desired_inner_w
        .saturating_add(frame_w)
        .clamp(min_outer_w, mw);
    let outer_h = desired_inner_h
        .saturating_add(frame_h)
        .clamp(min_outer_h, mh);
    let width = outer_w.saturating_sub(frame_w).max(1);
    let height = outer_h.saturating_sub(frame_h).max(1);
    let (x, y) = if area(best) == 0 {
        // 完全离屏：主屏工作区居中
        (
            mx + ((mw - outer_w) / 2) as i32,
            my + ((mh - outer_h) / 2) as i32,
        )
    } else {
        (
            rect.x.clamp(mx, mx + (mw - outer_w) as i32),
            rect.y.clamp(my, my + (mh - outer_h) as i32),
        )
    };
    WindowRect {
        x,
        y,
        width,
        height,
        frame_width: frame_w,
        frame_height: frame_h,
        scale_factor: target_scale,
    }
}

/// 恢复时实际应设置的 min_size（物理内尺寸）：正常屏 = 逻辑 900×600 × 当前 DPI；
/// 小屏/高 DPI 工作区不足时 = 当前纠正后的客户区（临时下调，不改持久化/默认值）。
pub fn effective_min_inner(rect: &WindowRect) -> (u32, u32) {
    let logical_w = (WINDOW_MIN_WIDTH as f64 * rect.scale_factor).round() as u32;
    let logical_h = (WINDOW_MIN_HEIGHT as f64 * rect.scale_factor).round() as u32;
    (rect.width.min(logical_w).max(1), rect.height.min(logical_h).max(1))
}

/// 持久化前的尺寸归一：小屏临时压小后，落库仍按逻辑最小 900×600（× 保存 DPI）记录，
/// 下次启动再按当时工作区临时夹取；不把临时 min_size 写成长期配置。
pub fn normalize_for_persist(mut rect: WindowRect) -> WindowRect {
    let min_w = (WINDOW_MIN_WIDTH as f64 * rect.scale_factor).round() as u32;
    let min_h = (WINDOW_MIN_HEIGHT as f64 * rect.scale_factor).round() as u32;
    rect.width = rect.width.max(min_w).min(WINDOW_MAX_SIDE);
    rect.height = rect.height.max(min_h).min(WINDOW_MAX_SIDE);
    rect
}

fn spec_of(key: &str) -> Option<&'static SettingSpec> {
    REGISTRY.iter().find(|s| s.key == key)
}

/// 键的文档化默认值（读点当前各自兜默认；本访问器供设置 UI / 未来静态检查取用，
/// 也让注册表的 default 列成为活数据而非死字段）。
pub fn default_of(key: &str) -> Option<&'static str> {
    spec_of(key).map(|s| s.default)
}

/// 读键：未注册键也照常读（返回该行的值或 None）——读面不设防，写面才收口。
pub fn get(conn: &Connection, key: &str) -> anyhow::Result<Option<String>> {
    use rusqlite::OptionalExtension;
    // 本机登录设置不参与数据库备份和恢复。GUI 和 MCP 共用只读入口。
    if key == "ui.launch" {
        return crate::startup::mode().map(|s| Some(s.to_owned()));
    }
    // 旧客户端仍会查询这个键。保留旧备份中的值，但只报告当前窗口的真实行为。
    if key == "ui.minimize_to_tray" {
        return Ok(Some("0".to_owned()));
    }
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

fn write(conn: &Connection, key: &str, value: &str) -> anyhow::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

/// 命令层写（GUI get/set_setting）：注册表白名单 + internal 拒绝 + 校验器。
pub fn set(conn: &Connection, key: &str, value: &str) -> anyhow::Result<()> {
    let Some(spec) = spec_of(key) else {
        return Err(super::validation(format!(
            "未知 settings 键: {key}（已注册键见 domain/settings.rs REGISTRY）"
        )));
    };
    if spec.internal {
        return Err(super::validation(format!("settings 键 {key} 为内部标记，不可经命令层写入")));
    }
    if !(spec.validate)(value) {
        return Err(super::validation(format!("settings.{key} 值非法: {value}")));
    }
    write(conn, key, value)
}

/// 内部写入（seed 标记等）：键须已注册，跳过 internal 门禁与校验器。
pub fn set_internal(conn: &Connection, key: &str, value: &str) -> anyhow::Result<()> {
    if spec_of(key).is_none() {
        return Err(super::validation(format!("未知 settings 键: {key}（先登记注册表）")));
    }
    write(conn, key, value)
}

/// MCP 只读白名单（补全批 G10）：settings **写面永久不开**（安全模型 §3.1 第 4 条），
/// 读面也只放 agent 对齐语境所需的键；其余注册键与 internal 标记一律校验类拒绝。
const MCP_READ_WHITELIST: &[&str] = &[
    "skills.dir", "export_dir", "pano_mode", "pano_stream_days", "theme", "ui.style",
    "ui.launch", "ui.minimize_to_tray",
];

/// MCP `get_setting` 入口：白名单 + 只读；白名单内未设置的键返回 None（= 用默认）
pub fn get_mcp(conn: &Connection, key: &str) -> anyhow::Result<Option<String>> {
    if !MCP_READ_WHITELIST.contains(&key) {
        return Err(super::validation(format!(
            "settings 键 {key} 不在 MCP 只读白名单内（可读：{}）",
            MCP_READ_WHITELIST.join(" / ")
        )));
    }
    get(conn, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_roundtrip() {
        let conn = crate::db::test_conn();
        settings_set_ok(&conn, "theme", "dark");
        assert_eq!(get(&conn, "theme").unwrap().as_deref(), Some("dark"));
        assert_eq!(get(&conn, "no-such-key").unwrap(), None);
    }

    fn settings_set_ok(conn: &Connection, key: &str, value: &str) {
        set(conn, key, value).unwrap();
    }

    #[test]
    fn unknown_and_internal_keys_rejected() {
        let conn = crate::db::test_conn();
        let e = set(&conn, "any.thing", "x").unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "未知键应为校验类错误: {e}");
        let e = set(&conn, "seed_version", "1").unwrap_err();
        assert!(e.to_string().contains("内部标记"), "{e}");
        // internal 走 set_internal 照常
        set_internal(&conn, "seed_version", "1").unwrap();
        assert_eq!(get(&conn, "seed_version").unwrap().as_deref(), Some("1"));
        // set_internal 也不收未注册键
        assert!(set_internal(&conn, "rogue", "1").is_err());
    }

    #[test]
    fn validators_reject_bad_values() {
        let conn = crate::db::test_conn();
        assert!(set(&conn, "theme", "blue").is_err());
        assert!(set(&conn, "theme", "auto").is_ok());
        assert!(set(&conn, "overdue_hour", "24").is_err());
        assert!(set(&conn, "overdue_hour", "abc").is_err());
        assert!(set(&conn, "overdue_hour", "21").is_ok());
        assert!(set(&conn, "pano_mode", "grid").is_err());
        assert!(set(&conn, "pano_mode", "macro").is_ok());
        assert!(set(&conn, "pano_stream_days", "0").is_err());
        assert!(set(&conn, "pano_stream_days", "91").is_err());
        assert!(set(&conn, "pano_stream_days", "30").is_ok());
        // 三枚全景窗口键（2026-10-15 拍板）：枚举白名单 + 注册表默认值
        assert!(set(&conn, "pano_dd_days", "7").is_err());
        assert!(set(&conn, "pano_dd_days", "15").is_err());
        assert!(set(&conn, "pano_dd_days", "14").is_ok());
        assert!(set(&conn, "pano_dd_days", "30").is_ok());
        assert!(set(&conn, "pano_macro_months", "36").is_err());
        assert!(set(&conn, "pano_macro_months", "全部").is_err());
        assert!(set(&conn, "pano_macro_months", "12").is_ok());
        assert!(set(&conn, "pano_macro_months", "24").is_ok());
        assert!(set(&conn, "pano_macro_months", "all").is_ok());
        assert_eq!(default_of("pano_dd_days"), Some("14"));
        assert_eq!(default_of("pano_macro_months"), Some("12"));
        assert!(set(&conn, "backup.enabled", "yes").is_err());
        assert!(set(&conn, "backup.enabled", "0").is_ok());
        assert!(set(&conn, "ui.current_project", "").is_ok());
        // agent.default_repo：空串（清除）可写；非空必须是已存在目录
        assert!(set(&conn, "agent.default_repo", "").is_ok());
        assert!(set(&conn, "agent.default_repo", "Z:\\no-such-dir-wb").is_err());
        let tmp = std::env::temp_dir();
        assert!(set(&conn, "agent.default_repo", &tmp.display().to_string()).is_ok());
    }

    #[test]
    fn legacy_tray_flag_cannot_hide_minimized_window() {
        let conn = crate::db::test_conn();
        let key = "ui.minimize_to_tray";
        assert_eq!(default_of(key), Some("0"));
        assert_eq!(get_mcp(&conn, key).unwrap().as_deref(), Some("0"));
        for saved in ["1", "true", "0", "false"] {
            set_internal(&conn, key, saved).unwrap();
            assert_eq!(get(&conn, key).unwrap().as_deref(), Some("0"));
            assert_eq!(get_mcp(&conn, key).unwrap().as_deref(), Some("0"));
            assert!(set(&conn, key, saved).is_err());
        }
    }

    /// 风格与主题分别存储，默认值由客户端解析。
    #[test]
    fn visual_style_is_independent_and_readable() {
        let conn = crate::db::test_conn();
        assert_eq!(default_of("ui.style"), Some("press"));
        assert_eq!(get_mcp(&conn, "ui.launch").unwrap().as_deref(), Some("unavailable"));
        assert!(set(&conn, "ui.launch", "tray").is_err());
        assert_eq!(get_mcp(&conn, "ui.style").unwrap(), None);
        set(&conn, "theme", "dark").unwrap();
        for style in ["press", "spectrum"] {
            set(&conn, "ui.style", style).unwrap();
            assert_eq!(get_mcp(&conn, "ui.style").unwrap().as_deref(), Some(style));
        }
        assert!(set(&conn, "ui.style", "dark").is_err());
        assert_eq!(get_mcp(&conn, "theme").unwrap().as_deref(), Some("dark"));
    }

    /// MCP 只允许读取白名单内的偏好，缺省返回 None。
    #[test]
    fn mcp_read_whitelist() {
        let conn = crate::db::test_conn();
        set(&conn, "pano_mode", "gantt").unwrap();
        assert_eq!(get_mcp(&conn, "pano_mode").unwrap().as_deref(), Some("gantt"));
        assert_eq!(get_mcp(&conn, "skills.dir").unwrap(), None); // 白名单内未设置 → None
        for key in ["backup.enabled", "ui.current_project", "agent.default_repo", "seed_version", "no.such"] {
            let e = get_mcp(&conn, key).unwrap_err();
            assert!(
                e.downcast_ref::<super::super::ValidationError>().is_some(),
                "{key} 应为校验类错误: {e}"
            );
        }
    }

    /// 窗口状态：合法 JSON 往返；过小/过大/坏 JSON/坏 DPI 一律 None（启动回落默认）；
    /// 旧版 JSON 缺 scale_factor 时按 1.0 兼容。
    #[test]
    fn window_state_parse_validation_roundtrip() {
        let r = WindowRect {
            x: -1200,
            y: 40,
            width: 1180,
            height: 800,
            frame_width: 16,
            frame_height: 39,
            scale_factor: 1.25,
        };
        let raw = serialize_window_state(&r);
        assert_eq!(parse_window_state(&raw), Some(r));
        let legacy = r#"{"x":-1200,"y":40,"width":1180,"height":800}"#;
        assert_eq!(
            parse_window_state(legacy),
            Some(WindowRect {
                x: -1200,
                y: 40,
                width: 1180,
                height: 800,
                frame_width: 0,
                frame_height: 0,
                scale_factor: 1.0,
            })
        );
        // 小屏保存的小客户区允许解析（恢复时再按工作区/最小逻辑尺寸夹取）
        assert!(parse_window_state(r#"{"x":0,"y":0,"width":800,"height":450}"#).is_some());
        for bad in [
            "{",
            "null",
            r#"{"x":0,"y":0,"width":0,"height":800}"#,
            r#"{"x":0,"y":0,"width":1180,"height":0}"#,
            r#"{"x":0,"y":0,"width":10001,"height":800}"#,
            r#"{"x":0,"y":0,"width":1180,"height":800,"frame_width":1001}"#,
            r#"{"x":0,"y":0}"#,
            r#"{"x":0,"y":0,"width":1180,"height":800,"scale_factor":0}"#,
            r#"{"x":0,"y":0,"width":1180,"height":800,"scale_factor":9}"#,
        ] {
            assert!(parse_window_state(bad).is_none(), "应拒绝: {bad}");
        }
    }

    fn rect(x: i32, y: i32, width: u32, height: u32, fw: u32, fh: u32, scale: f64) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
            frame_width: fw,
            frame_height: fh,
            scale_factor: scale,
        }
    }

    /// 工作区纠正：负坐标、任务栏（工作区高 1040 而非 1080）、外框边距、DPI、极小屏。
    #[test]
    fn window_rect_multiscreen_correction() {
        // 主屏工作区扣掉 40px 任务栏；副屏在左侧（负坐标）
        let primary = (0, 0, 1920, 1040, 1.0);
        let secondary = (-1920, 0, 1920, 1040, 1.0);
        // 副屏工作区内（负坐标）→ 原样保留
        let on_secondary = rect(-1500, 100, 1180, 800, 16, 39, 1.0);
        assert_eq!(
            correct_window_rect(on_secondary, &[primary, secondary]),
            on_secondary
        );
        // 完全离屏（旧副屏坐标，副屏已拔）→ 主屏工作区居中（按外框）
        let offscreen = rect(-3000, 500, 1180, 800, 16, 39, 1.0);
        let fixed = correct_window_rect(offscreen, &[primary]);
        assert_eq!(fixed, rect(362, 100, 1180, 800, 16, 39, 1.0));
        // 部分越界 → 外框（1180+16 × 800+39）完整收进工作区，任务栏高度 1040 生效
        let hanging = rect(1800, 1000, 1180, 800, 16, 39, 1.0);
        let fixed = correct_window_rect(hanging, &[primary]);
        assert!(fixed.x + fixed.outer_width() as i32 <= 1920);
        assert!(fixed.y + fixed.outer_height() as i32 <= 1040);
        assert_eq!((fixed.width, fixed.height), (1180, 800));
        assert_eq!(fixed.x, 1920 - 1196);
        assert_eq!(fixed.y, 1040 - 839);
        // 客户区等屏宽但外框更大 → 仍按外框夹取，不能越界
        let full_width = rect(0, 0, 1920, 700, 16, 39, 1.0);
        let fixed = correct_window_rect(full_width, &[primary]);
        assert!(fixed.outer_width() <= 1920, "{fixed:?}");
        assert_eq!(fixed.width, 1904, "外框边距 16 必须从客户区扣掉");
        // 超出工作区尺寸 → 外框夹到工作区；无显示器信息 → 原样
        let huge = rect(0, 0, 4000, 3000, 16, 39, 1.0);
        let fixed = correct_window_rect(huge, &[primary]);
        assert_eq!((fixed.outer_width(), fixed.outer_height()), (1920, 1040));
        assert_eq!((fixed.width, fixed.height), (1904, 1001));
        assert_eq!(correct_window_rect(huge, &[]), huge);

        // DPI 100% → 150%：逻辑 1180×800 + 边距 16×39 同比例放大
        let hd = rect(100, 100, 1180, 800, 16, 39, 1.0);
        let scaled = correct_window_rect(hd, &[(0, 0, 2560, 1440, 1.5)]);
        assert_eq!((scaled.width, scaled.height), (1770, 1200));
        assert_eq!((scaled.frame_width, scaled.frame_height), (24, 59));
        assert_eq!(scaled.scale_factor, 1.5);
        // 反向 150% → 100%
        let uhd = rect(0, 0, 1770, 1200, 24, 59, 1.5);
        let scaled = correct_window_rect(uhd, &[(0, 0, 1920, 1040, 1.0)]);
        assert_eq!((scaled.width, scaled.height), (1180, 800));
        assert_eq!((scaled.frame_width, scaled.frame_height), (16, 39));
        assert_eq!(scaled.scale_factor, 1.0);

        // 小屏 + 高 DPI：逻辑 900×600 超出工作区 → 临时压到工作区，外框不越界
        let tiny = rect(0, 0, 1180, 800, 16, 39, 1.0);
        let small = correct_window_rect(tiny, &[(0, 0, 1280, 680, 1.5)]);
        assert!(small.outer_width() <= 1280 && small.outer_height() <= 680, "{small:?}");
        assert_eq!((small.outer_width(), small.outer_height()), (1280, 680));
        // 正常屏有效 min 仍是逻辑 900×600（按 DPI 换算物理值）；小屏则等于纠正后的客户区
        assert_eq!(effective_min_inner(&rect(0, 0, 1180, 800, 16, 39, 1.0)), (900, 600));
        assert_eq!(effective_min_inner(&rect(0, 0, 1770, 1200, 24, 59, 1.5)), (1350, 900));
        assert_eq!(effective_min_inner(&small), (small.width, small.height));
        // 保存语义：小屏临时压小不写入长期最小尺寸（按保存 DPI 恢复到逻辑 900×600）
        let saved = normalize_for_persist(rect(0, 0, 800, 450, 16, 39, 1.5));
        assert_eq!((saved.width, saved.height), (1350, 900));
        assert_eq!((saved.frame_width, saved.frame_height), (16, 39));
    }
}
