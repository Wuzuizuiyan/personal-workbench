#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// 试用包专用。在 Tauri、数据库、备份、日志和 Pi 启动前拒绝意外的默认目录回落。
#[cfg(feature = "desktop-review")]
fn review_entry_valid() -> bool {
    use std::path::PathBuf;
    let path = |key: &str| std::env::var(key).ok().map(PathBuf::from);
    let Some(root) = path("WORKBENCH_DATA_DIR") else { return false };
    std::env::var("WORKBENCH_REVIEW_ENTRY").as_deref() == Ok("20261217")
        && root.is_absolute()
        && root.parent().is_some()
        && workbench_lib::db::data_root() == root
        && path("WORKBENCH_DB_PATH") == Some(root.join("workbench.db"))
        && path("WORKBENCH_PI_ROOT") == Some(root.join("pi"))
        && path("WEBVIEW2_USER_DATA_FOLDER") == Some(root.join("webview"))
}

// 单二进制多模式入口：
//   默认                 → Tauri GUI（托盘常驻）
//   --team-mcp <UUID>    → 本机本人授予的独立团队 MCP，启动不接入个人空间
//   --mcp                → stdio MCP Server（独立进程，共享 SQLite）
//   --sync-admin         → 本机同步管理，一次操作仅走 stdin / stdout
//   --seed-demo          → 注入《星屑旅人》演示数据后退出
//   --isolation-probe    → 只打印隔离能力标识与解析根（不打开 DB / 不写文件）
// release 下无控制台，CLI 模式的成功/失败信息落 workbench.log（与数据库同目录）；
// debug 构建同时打印到 stderr 便于开发。
fn main() {
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn umask(mask: u32) -> u32;
        }
        // 在启动其他线程前限制本进程新建的个人库、备份和日志权限。
        unsafe { umask(0o077) };
    }
    let args: Vec<String> = std::env::args().collect();

    // A mixed team/personal command must never fall through to a personal
    // workspace. This path opens no GUI, database, plugin, log or settings.
    if args.iter().skip(1).any(|a| {
        let flag=a.trim().trim_start_matches(['-', '/']).to_ascii_lowercase().replace('_',"-");
        flag.starts_with("team") || flag.starts_with("mcp-team")
    }) {
        if args.len() != 3 || args[1] != "--team-mcp" || uuid::Uuid::parse_str(&args[2]).is_err() {
            std::process::exit(64);
        }
        std::process::exit(workbench_lib::team_stdio(&args[2]));
    }

    // 隔离能力探针（测试脚本第一步调用）：只做**路径解析并打印**，不打开数据库、
    // 不建目录、不写任何文件。旧二进制没有本分支/标识时，脚本静态查标记即拒绝执行。
    if args.iter().any(|a| a == "--isolation-probe") {
        const MARKER: &str = "WORKBENCH_ISOLATION_V1";
        let root = workbench_lib::db::data_root();
        let db = workbench_lib::db::db_path();
        let home = root.join("个人工作台");
        println!("{MARKER}");
        #[cfg(feature = "desktop-review")]
        println!("WORKBENCH_REVIEW_V1");
        println!("data_root={}", root.display());
        println!("db_path={}", db.display());
        println!("skills_root={}", home.join("skills").display());
        println!("plugins_root={}", home.join("plugins").display());
        println!("export_root={}", home.display());
        std::process::exit(0);
    }

    #[cfg(feature = "desktop-review")]
    if !review_entry_valid() {
        let msg = "请从验收包顶层的「开始验收.cmd」或「空白体验.cmd」启动。\n本次没有打开任何工作台数据。";
        eprintln!("{msg}");
        #[cfg(windows)]
        if args.len() == 1 {
            rfd::MessageDialog::new()
                .set_title("个人工作台 · 验收版")
                .set_description(msg)
                .show();
        }
        std::process::exit(78);
    }
    if args.len() == 2 && args[1] == "--sync-admin" {
        std::process::exit(workbench_lib::sync::maintenance_cli());
    }
    if args.iter().any(|a| a == "--mcp") {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        if let Err(e) = rt.block_on(workbench_lib::mcp::run_stdio()) {
            workbench_lib::log_line(&format!("MCP server error: {e:#}"));
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--seed-demo") {
        match workbench_lib::seed_demo_cli() {
            Ok(n) => {
                workbench_lib::log_line(&format!("演示数据注入完成：{n} 条记录"));
                std::process::exit(0);
            }
            Err(e) => {
                workbench_lib::log_line(&format!("演示数据注入失败: {e:#}"));
                std::process::exit(1);
            }
        }
    }

    workbench_lib::run();
}
