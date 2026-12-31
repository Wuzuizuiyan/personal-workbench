//! Desktop-only, explicit allowlist. Never pass a client-supplied name to
//! Tauri or to the shared plugin router. Queries and actions are disjoint.
use super::{extensions, review, DesktopCallParams, DesktopResponse};
use crate::{
    backup, backup_commands,
    commands::{self, materials, AppState, State},
    db,
    domain::{plugins, settings, skills},
};
use anyhow::{bail, ensure, Context, Result};
use rmcp::{handler::server::wrapper::Json, ErrorData as McpError};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const QUERIES: &[&str] = &[
    "get_update_status",
    "plugin_update_status request_id",
    "plugin_inventory",
    "list_plugin_records plugin_id collection prefix? include_archived? limit? offset?",
    "read_plugin_record plugin_id collection key revision?",
    "plugin_receipt request_id caller?",
    "discover query? project_id? source? kind? capabilities_only? history? offset? limit? byte_budget?",
    "describe_object object project_id? offset? limit?",
    "search_workspace query detail",
    "list_runs project_id? todo_id? provider? object? active? offset? limit?",
    "read_run run_id after? limit?",
    "list_boards_progress",
    "list_board_open_counts",
    "list_todos_by_date date",
    "list_todos_for_day date",
    "list_calendar_todos from to project_id?",
    "get_backlog_count project_id?",
    "list_calendar_note_dates from to project_id?",
    "list_notes_by_date date project_id?",
    "get_pano_summary project_id?",
    "get_pano_gantt project_id?",
    "get_pano_macro",
    "get_migration_report",
    "get_export_dir",
    "get_project_materials project_id?",
    "list_plugins",
    "read_plugin_entry id expected?",
    "inspect_plugin_extension id",
    "get_change_revision",
    "skill_catalog",
    "list_skill_proposals",
    "preview_skill_revision todo_id",
    "backup_progress operation_id",
    "preview_backup_file path",
    "list_backups",
    "review_status request_id",
    "team_connection",
    "plugin_settings id expected",
    "workspace_sync action details?",
    "get_preferences",
    "get_plugins_dir",
];

const ACTIONS: &[&str] = &[
    "set_update_auto_check enabled",
    "check_for_updates",
    "download_desktop_update version file_name",
    "download_plugin_update plugin_id version file_name",
    "prepare_plugin_update plugin_id version file_name",
    "install_plugin_update request_id expected",
    "export_plugin_data plugin_id",
    "execute_plugin plugin_id action params request_id expected?",
    "register_object object project_id? title summary locator version availability metadata? expected_revision?",
    "start_run project_id todo_id? expected_todo? exclusive? origin event",
    "append_run run_id expected_revision expected_todo? event",
    "update_board id name? color? expected",
    "archive_board id archived expected",
    "delete_board id expected",
    "set_board_manual_progress id pct expected",
    "reorder_boards ids expected",
    "reorder_todos status board_id? order",
    "delete_todo id expected",
    "restore_todo id",
    "delete_quick_note id",
    "restore_quick_note id",
    "note_to_decision note_id",
    "delete_milestone id",
    "restore_milestone id",
    "export_report period_type period_key",
    "export_today",
    "export_all_json",
    "set_setting key value",
    "cancel_backup_wait operation_id",
    "delete_project id",
    "reorder_projects ids",
    "update_link_folder id name",
    "delete_link_folder id",
    "update_link id expected title? url? note?",
    "delete_link id",
    "restore_link id",
    "propose_skill_template name",
    "ensure_skill_reference_proposal",
    "backup_now operation_id?",
    "create_full_backup operation_id?",
];

const REVIEW: &[&str] = &[
    "request_plugin_update request_id expected",
    "open_team server?",
    "open_plugins_dir",
    "open_link id expected_url?",
    "reselect_link_file id expected_url target_url",
    "open_skills_dir",
    "set_plugin_extension id expected enabled",
    "apply_skill_revision todo_id fingerprint",
    "recover_skill_transactions",
    "restore_full_backup path package_sha256",
    "plugin_settings id expected revision request",
    "set_export_dir dir",
    "seed_demo",
    "workspace_sync action address? name? preview? token? choice? patch? offline? keep_local?",
];

const DIRECT: &[&str] = &[
    "list_boards",
    "create_board",
    "get_todo",
    "create_todo",
    "update_todo",
    "set_todo_status",
    "complete_todo",
    "list_backlog",
    "schedule_todo",
    "add_quick_note",
    "update_quick_note",
    "search_notes",
    "list_decisions",
    "create_decision",
    "resolve_decision",
    "drop_decision",
    "list_milestones",
    "create_milestone",
    "update_milestone",
    "complete_milestone",
    "list_report_completions",
    "get_work_focus",
    "get_event_stream",
    "get_upcoming",
    "get_setting",
    "list_projects",
    "create_project",
    "update_project",
    "archive_project",
    "list_link_folders",
    "create_link_folder",
    "list_links",
];

const ALIASES: &[(&str, &str)] = &[
    ("list_todos_range", "list_todos"),
    ("list_todos_page", "list_todos"),
    ("list_decisions_page", "list_decisions"),
    ("get_report", "read_report"),
    ("append_report_section", "write_report_section"),
    ("get_day_bundle", "get_day"),
    ("create_link", "add_link"),
];
const PREFERENCES: &[&str] = &[
    "theme",
    "ui.style",
    "ui.current_project",
    "pano_mode",
    "pano_stream_days",
    "pano_dd_days",
    "pano_macro_months",
    "overdue_hour",
];
const PRIVATE: &[&str] = &[
    "plugins.dir",
    "skills.dir",
    "export_dir",
    "backup.enabled",
    "ui.launch",
];

pub(super) fn catalog() -> Value {
    let mut out = Vec::new();
    for (names, tool, approval) in [
        (QUERIES, "desktop_query", false),
        (ACTIONS, "desktop_action", false),
        (REVIEW, "desktop_action", true),
    ] {
        for spec in names {
            let mut words = spec.split_ascii_whitespace();
            let name = words.next().unwrap();
            let route = if name == "create_full_backup" {
                name
            } else {
                tool
            };
            out.push(json!({"action":name,"tool":route,"params":words.collect::<Vec<_>>(),"review":approval}));
        }
    }
    for (name, tool) in DIRECT
        .iter()
        .map(|s| (*s, *s))
        .chain(ALIASES.iter().copied())
    {
        out.push(json!({"action":name,"tool":tool}));
    }
    json!({"items":out, "preferences":PREFERENCES,"review_preferences":PRIVATE,
    "guide":[
        "reselect_link_file 只处理 text_only 的本机资料。传 id、expected_url、target_url（file:/// 本机完整地址）。如本人已在主窗口委托相同资料和文件，会自动匹配单次许可并完成。未委托则提交一次核对，按 review_status 回查后再读 list_links。不会打开文件。",
        "版本更新先查 get_update_status，手动检查用 check_for_updates。download_desktop_update 仅校验保存，不启动程序。插件用 prepare_plugin_update 检查配套与权限。已有本机委托时凭 request_id、expected 调 install_plugin_update；否则经 request_plugin_update 申请一次。用 plugin_update_status 核对最终结果，另查 list_plugin_extensions 验证可用。勿把文字同意当成授权凭据。",
        "已批准扩展的写入需要可回查时，用 execute_plugin 传 plugin_id、action、params、稳定 request_id。先查 plugin_receipt，再决定如何继续。停用后，plugin_inventory、list_plugin_records、read_plugin_record、export_plugin_data 仍可取回用户资料。",
        "discover 用 query 按需找对象与工具，按 next_offset 续读。describe_object 传 object {source,kind,id} 核对版本、依赖、授权与相关执行。register_object 只维护 external/ 来源，更新带 expected_revision，metadata 可含 keywords、refs 和 capability。",
        "list_runs 可按项目、待办、提供者或 object {source,kind,id} 查执行摘要。read_run 默认只取原约定和最新事件，历史从 after=0 开始按 next_after 续读。",
        "start_run 的 origin 含 goal、authorization，可附 why、deliverables、boundaries、basis。event 含 actor、kind、state、summary，details 可含 action、deliverable、next、blockers、evidence、refs。状态为 running、waiting、failed、cancelled 或 completed。append_run 必须带读到的 expected_revision。授权描述只供核对，不授予操作权限。",
        "修改、归档、删除、校准板块须带 expected 板块快照。排序传 list_boards(include_archived=true) 返回的完整原序数组作 expected，ids 为目标全序。",
        "按 tool 选入口。专用工具直接使用其 schema。通用入口传 {action,params}，? 表示可省略，日期用 YYYY-MM-DD。",
        "删除待办和编辑链接的 expected 是刚读到的完整记录。排序 ids 为有序 ID 数组，order 每项含 id、board_id、project_id、sort_order。手动进度 pct 为整数或 null。",
        "set_setting 的 value 为字符串。review_preferences 中的设置需本人确认。get_preferences 可批量查看。内部设置和凭据不可读取。",
        "create_full_backup 可传正整数 operation_id 供同一连接查进度、取消等待。list_backups 列出本机完整包，预览和恢复请传其 path，恢复还需预览的 package_sha256。",
        "插件 expected 取 inspect_plugin_extension 的 fingerprint。保存设置传当前 revision 和 request {id,values}。Skill 的 fingerprint 来自 preview_skill_revision。",
        "workspace_sync 的 params.action 在查询时取 status、preview、conflicts 或 verify。发起变更可用 pair(address,name，票据由本人填写)、confirm(preview)、pause、resume、run、resolve(token,choice,patch?)、detach(offline?,keep_local?)。",
        "team_connection 无参数，仅看当前工作区本机登录和期限。status 为 signed_in、signed_out、expired 或 unavailable。server_verified 始终为 false，未联网核实权限或服务。个人 MCP 不能读取团队内容或使用成员身份。",
        "open_team 申请打开团队页。server 可省略，或填写 HTTPS 根地址，如 https://team.example:9466。主窗口本人确认后，未登录时只预填空白地址，已有登录不切换。completed 仅表示已打开页面，核对、论坛登录及按项目授权 AI 均由本人操作。团队 AI 另接 --team-mcp。",
        "review 为 true 时由工作台展示申请。仅本人能确认。用 desktop_query 的 review_status 传 request_id 回查，超时或不明确时先核对实际状态，不重复执行。"
    ]})
}

pub(super) async fn call(
    db: PathBuf,
    request: DesktopCallParams,
    write: bool,
) -> Result<Json<DesktopResponse>, McpError> {
    let outcome = tokio::task::spawn_blocking(move || {
        let params = request.params.unwrap_or_else(|| json!({}));
        if crate::updater::handles(&request.action) {
            validate(&request.action, &params, write)?;
            // This worker has no DB lock. Reuse the MCP runtime for the network
            // phase and keep the existing validation/transport error boundary.
            return tokio::runtime::Handle::current()
                .block_on(crate::updater::desktop_operation(db, &request.action, params));
        }
        execute(&db, &request.action, &params, write)
    })
    .await
    .map_err(|_| McpError::internal_error("操作中断，请核对工作台状态", None))?;
    outcome
        .map(|result| Json(DesktopResponse { result }))
        .map_err(|e| McpError::invalid_params(format!("{e:#}"), None))
}

fn field<T: DeserializeOwned>(p: &Value, name: &str) -> Result<T> {
    serde_json::from_value(p[name].clone()).with_context(|| format!("请核对参数 {name}"))
}

fn checked(s: Result<impl serde::Serialize, String>) -> Result<Value> {
    Ok(serde_json::to_value(s.map_err(anyhow::Error::msg)?)?)
}

pub(super) fn validate(action: &str, p: &Value, write: bool) -> Result<bool> {
    let fields = p.as_object().context("params 应为对象")?;
    let find = |list: &'static [&'static str]| {
        list.iter()
            .copied()
            .find(|spec| spec.split_ascii_whitespace().next() == Some(action))
    };
    let review = write && find(REVIEW).is_some();
    let spec = find(if review {
        REVIEW
    } else if write {
        ACTIONS
    } else {
        QUERIES
    })
    .context("请按 list_desktop_operations 所示入口和操作名调用")?;
    let args: Vec<_> = spec.split_ascii_whitespace().skip(1).collect();
    for key in fields.keys() {
        ensure!(
            args.iter().any(|s| s.trim_end_matches('?') == key),
            "未知参数 {key}"
        );
    }
    for key in args {
        ensure!(
            key.ends_with('?') || fields.contains_key(key),
            "缺少参数 {key}"
        );
    }
    if action == "open_team" {
        if let Some(server) = p.get("server") {
            ensure!(
                server.as_str().is_some_and(crate::team::is_review_origin),
                "server 请填写 HTTPS 根地址，仅含协议、主机和可选端口"
            );
        }
    }
    if action == "workspace_sync" {
        let mode = p["action"].as_str().unwrap_or("");
        ensure!(
            if write {
                matches!(
                    mode,
                    "pair" | "confirm" | "run" | "pause" | "resume" | "resolve" | "detach"
                )
            } else {
                matches!(mode, "status" | "conflicts" | "preview" | "verify")
            },
            "同步操作或读写入口不正确"
        );
    }
    if action == "set_setting" {
        let key = p["key"].as_str().context("缺少偏好键")?;
        ensure!(p["value"].is_string(), "偏好值应为字符串");
        if PRIVATE.contains(&key) {
            return Ok(true);
        }
        ensure!(PREFERENCES.contains(&key), "不支持修改此设置");
    }
    Ok(review)
}

fn execute(db: &Path, action: &str, p: &Value, write: bool) -> Result<Value> {
    if validate(action, p, write)? {
        if action == commands::reselect::ACTION {
            return commands::reselect::mcp(db, p);
        }
        return review::submit(db, action, p);
    }
    if action == "team_connection" {
        return Ok(crate::team::local_connection(db));
    }
    match action{
        "plugin_inventory"|"list_plugin_records"|"read_plugin_record"|"plugin_receipt"=>return extensions::read_user_data(db,action,p),
        "export_plugin_data"=>return extensions::export_user_data(db,p["plugin_id"].as_str().context("缺少插件编号")?),
        "execute_plugin"=>return extensions::execute_with_receipt(db,p.clone()),
        _=>{}
    }
    if action=="search_workspace"{
        let detail:bool=field(p,"detail")?;
        return extensions::lookup(db,if detail{"describe_object"}else{"discover"},p["query"].clone(),None);
    }
    if matches!(action,"discover"|"describe_object"){
        return extensions::lookup(db,action,p.clone(),None);
    }
    if workbench_mcp::workspace::is_write(action) == Some(write) {
        let c = db::connect(db)?;
        return workbench_mcp::workspace::call(&c.context(), workbench_mcp::workspace::Caller::Local, action, p.clone(), write);
    }
    let app = AppState {
        db_path: db.to_owned(),
    };
    let s = State(&app);
    macro_rules! param {
        ($key:ident) => {
            field(p, stringify!($key))?
        };
    }
    macro_rules! cmd { ($name:ident $(,$key:ident)*)=>{checked(commands::$name(s,$(param!($key)),*))} }
    macro_rules! material { ($name:ident $(,$key:ident)*)=>{checked(materials::$name(s,$(param!($key)),*))} }
    match action {
        "list_boards_progress" => cmd!(list_boards_progress),
        "list_board_open_counts" => cmd!(list_board_open_counts),
        "list_todos_by_date" => cmd!(list_todos_by_date, date),
        "list_todos_for_day" => cmd!(list_todos_for_day, date),
        "list_calendar_todos" => cmd!(list_calendar_todos, from, to, project_id),
        "get_backlog_count" => cmd!(get_backlog_count, project_id),
        "list_calendar_note_dates" => cmd!(list_calendar_note_dates, from, to, project_id),
        "list_notes_by_date" => cmd!(list_notes_by_date, date, project_id),
        "get_pano_summary" => cmd!(get_pano_summary, project_id),
        "get_pano_gantt" => cmd!(get_pano_gantt, project_id),
        "get_pano_macro" => cmd!(get_pano_macro),
        "get_migration_report" => cmd!(get_migration_report),
        "get_export_dir" => cmd!(get_export_dir),
        "get_project_materials" => material!(get_project_materials, project_id),
        "list_plugins" => cmd!(list_plugins),
        "update_board" => cmd!(update_board, id, expected, name, color),
        "archive_board" => cmd!(archive_board, id, archived, expected),
        "delete_board" => cmd!(delete_board, id, expected),
        "set_board_manual_progress" => cmd!(set_board_manual_progress, id, pct, expected),
        "reorder_boards" => cmd!(reorder_boards, ids, expected),
        "reorder_todos" => cmd!(reorder_todos, status, board_id, order),
        "delete_todo" => cmd!(delete_todo, id, expected),
        "restore_todo" => cmd!(restore_todo, id),
        "delete_quick_note" => cmd!(delete_quick_note, id),
        "restore_quick_note" => cmd!(restore_quick_note, id),
        "note_to_decision" => cmd!(note_to_decision, note_id),
        "delete_milestone" => cmd!(delete_milestone, id),
        "restore_milestone" => cmd!(restore_milestone, id),
        "export_report" => cmd!(export_report, period_type, period_key),
        "export_today" => cmd!(export_today),
        "set_setting" => cmd!(set_setting, key, value),
        "delete_project" => cmd!(delete_project, id),
        "reorder_projects" => cmd!(reorder_projects, ids),
        "update_link_folder" => material!(update_link_folder, id, name),
        "delete_link_folder" => material!(delete_link_folder, id),
        "update_link" => material!(update_link, id, title, url, note, expected),
        "delete_link" => material!(delete_link, id),
        "restore_link" => material!(restore_link, id),
        "get_preferences" => {
            let c = db::connect(db)?;
            let mut values = json!({});
            for &key in PREFERENCES.iter().chain(PRIVATE) {
                values[key] = json!(settings::get(&c, key)?);
            }
            values["ui.minimize_to_tray"] = json!(settings::get(&c, "ui.minimize_to_tray")?);
            Ok(values)
        }
        "get_change_revision" => Ok(json!(db::revision::current(&*db::connect(db)?)?)),
        "export_all_json" => Ok(json!(crate::export::json::export_all_snapshot(db, None)?)),
        "get_plugins_dir" => Ok(json!(plugins::plugins_root(&*db::connect(db)?))),
        "inspect_plugin_extension" => Ok(serde_json::to_value(extensions::inspect(
            &*db::connect(db)?,
            db,
            &field::<String>(p, "id")?,
        )?)?),
        "read_plugin_entry" => Ok(json!(extensions::desktop_entry(
            db.to_owned(),
            &field::<String>(p, "id")?,
            field::<Option<String>>(p, "expected")?.as_deref()
        )?)),
        "plugin_settings" => extensions::configure(
            db.to_owned(),
            &field::<String>(p, "id")?,
            &field::<String>(p, "expected")?,
            None,
            json!({}),
        ),
        "skill_catalog" => Ok(json!({"help":skills::HELP,"templates":skills::TEMPLATES})),
        "list_skill_proposals" => Ok(json!(skills::proposal::list(&*db::connect(db)?)?)),
        "preview_skill_revision" => Ok(json!(skills::proposal::preview(
            &*db::connect(db)?,
            &field::<String>(p, "todo_id")?
        )?)),
        "propose_skill_template" => Ok(json!(skills::propose_template(
            &*db::connect(db)?,
            &field::<String>(p, "name")?
        )?)),
        "ensure_skill_reference_proposal" => {
            Ok(json!(skills::proposal::ensure_reference_proposal(
                &*db::connect(db)?,
                crate::skill_commands::REFERENCE_CANDIDATE
            )?))
        }
        "workspace_sync" => crate::sync::control(db, p.clone()),
        "review_status" => review::status(db, &field::<String>(p, "request_id")?),
        "create_full_backup" | "backup_now" => create(db, param!(operation_id)),
        "list_backups" => list_backups(db),
        "preview_backup_file" => Ok(json!(backup::preview_backup(db, &backup_path(db, p)?)?)),
        "backup_progress" => checked(backup_commands::progress(param!(operation_id))),
        "cancel_backup_wait" => checked(backup_commands::cancel_op(param!(operation_id))),
        _ => bail!("未知操作"),
    }
}

#[test]
fn board_operations_require_the_observed_record_and_reject_stale_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("test.db");
    let c = db::open_initialized(&path).unwrap();
    let board = crate::domain::boards::create(&c.context(), "原名", "#123456").unwrap();
    let rename = json!({"id":board.id, "name":"新名", "expected":board});
    assert!(validate("update_board", &json!({"id":board.id, "name":"遗漏快照"}), true).is_err());
    let changed = execute(&path, "update_board", &rename, true).unwrap();
    let stale = json!({"id":board.id, "pct":50, "expected":board});
    assert!(execute(&path, "set_board_manual_progress", &stale, true).is_err());
    let fresh = json!({"id":board.id, "pct":50, "expected":changed});
    let saved = execute(&path, "set_board_manual_progress", &fresh, true).unwrap();
    assert_eq!(saved["name"], "新名");
    assert_eq!(saved["manual_progress"], 50);
}

fn home(db: &Path) -> Result<PathBuf> {
    let dir = db::backup::backup_dir(db);
    skills::target::check_root(&dir)?;
    Ok(dir)
}

pub(super) fn backup_path(db: &Path, p: &Value) -> Result<PathBuf> {
    let raw = PathBuf::from(field::<String>(p, "path")?);
    let name = raw
        .file_name()
        .and_then(|s| s.to_str())
        .context("请选择本机备份目录里的备份文件")?;
    ensure!(
        name.ends_with(".json") && !name.contains(':') && !name.contains('\0'),
        "需要普通 JSON 备份"
    );
    let path = home(db)?.join(name);
    ensure!(
        (raw == path || raw == Path::new(name))
            && !skills::target::is_link(&path)
            && path.is_file(),
        "请使用 list_backups 返回的本机文件"
    );
    Ok(path)
}

fn list_backups(db: &Path) -> Result<Value> {
    let dir = home(db)?;
    let mut items = Vec::new();
    if dir.try_exists()? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json")
                || skills::target::is_link(&path)
                || !path.is_file()
            {
                continue;
            }
            let meta = entry.metadata()?;
            let modified = chrono::DateTime::<chrono::Utc>::from(meta.modified()?).to_rfc3339();
            items.push(json!({"path":path,"modified":modified,"bytes":meta.len()}));
        }
    }
    items.sort_by(|a, b| b["modified"].as_str().cmp(&a["modified"].as_str()));
    Ok(json!({"items":items}))
}

fn create(db: &Path, id: Option<u64>) -> Result<Value> {
    let id = id.unwrap_or_else(|| (uuid::Uuid::new_v4().as_u128() as u64 & ((1 << 53) - 1)).max(1));
    let (_guard, cancel) = backup_commands::begin_op(id).map_err(anyhow::Error::msg)?;
    let dir = home(db)?;
    fs::create_dir_all(&dir)?;
    let path = home(db)?.join(format!("workbench-full-{}.json", db::new_id()));
    let created = backup::create_backup(
        db,
        &path,
        "full",
        "mcp-backup",
        Duration::from_secs(300),
        Some(&cancel),
    )?;
    let preview = backup::preview_backup(db, &path)
        .with_context(|| format!("已写入 {}，回读失败", created.path))?;
    ensure!(
        preview.can_restore && preview.package_sha256 == created.package_sha256,
        "已写入 {}，校验未通过，请勿用于恢复",
        created.path
    );
    let mut out = serde_json::to_value(created)?;
    out["operation_id"] = json!(id);
    out["can_restore"] = json!(true);
    out["warnings"] = json!(preview.warnings);
    Ok(out)
}
