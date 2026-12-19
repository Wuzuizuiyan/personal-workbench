//! 种子数据：首次启动默认板块（产品拍板新装不再预置，回归全自定义，留空表）；
//! 可选《星屑旅人》演示数据（设置页按钮 / --seed-demo，板块自查存在，不依赖默认种子）。

use rusqlite::Connection;

/// 新装默认板块：留空（回归全自定义）。保留常量是为 ensure_default_boards 的
/// 事务/幂等结构维持现状——循环体零次执行，只写 seed_version 标记。
const DEFAULT_BOARDS: &[(&str, &str)] = &[];

/// 《星屑旅人》演示板块（色值沿用原默认板块）：demo 注入前按名字自查存在性，
/// 不存在才插入，因此零板块的新装库也能直接注入。
const DEMO_BOARDS: &[(&str, &str)] = &[
    ("程序", "#5b8def"),
    ("美术", "#e8833a"),
    ("关卡", "#5dbb6a"),
    ("音乐", "#a678e3"),
];

/// 首次启动：settings.seed_version 不存在时写入标记（默认板块已留空，不插任何行）。
/// check-then-act 必须在 IMMEDIATE 事务内——GUI 与 --mcp 同时首启同一新库时，
/// 否则两进程都读到「未种子」导致默认板块重复插入。
pub fn ensure_default_boards(conn: &Connection) -> anyhow::Result<()> {
    // transaction_with_behavior 需要 &mut，这里手动 BEGIN IMMEDIATE（&Connection 场景）
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| -> anyhow::Result<()> {
        let seeded = crate::domain::settings::get(conn, "seed_version")
            .ok()
            .flatten()
            .is_some();
        if seeded {
            return Ok(());
        }
        let now = super::now_ts();
        for (i, (name, color)) in DEFAULT_BOARDS.iter().enumerate() {
            conn.execute(
                "INSERT INTO boards (id, name, color, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                rusqlite::params![super::new_id(), name, color, i as i64, now],
            )?;
        }
        crate::domain::settings::set_internal(conn, "seed_version", "1")?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            conn.execute_batch("COMMIT")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn d(offset: i64) -> String {
    (chrono::Local::now() + chrono::Duration::days(offset))
        .format("%Y-%m-%d")
        .to_string()
}

/// 注入《星屑旅人》演示数据（原型 index.html 中的模拟数据，日期以今天为 D(0) 动态换算）。
/// 返回插入记录数。重复注入由 settings.demo_seeded 防止。
pub fn seed_demo_data(conn: &Connection) -> anyhow::Result<usize> {
    // transaction_with_behavior 需要 &mut，这里手动 BEGIN IMMEDIATE（&Connection 场景）——
    // 与 ensure_default_boards 同一模式：check-then-act 必须在 IMMEDIATE 事务内，
    // 否则 GUI（seed_demo 命令）与 --seed-demo CLI 并发注入时，两进程都读到「未注入」，
    // 中途失败还会留下部分数据且无标记（重跑整批重复注入）。
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result = seed_demo_data_inner(conn);
    match result {
        Ok(n) => {
            conn.execute_batch("COMMIT")?;
            Ok(n)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn seed_demo_data_inner(conn: &Connection) -> anyhow::Result<usize> {
    anyhow::ensure!(
        !conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_state)", [], |r| r.get::<_, bool>(0))?,
        "已绑定同步空间，不能注入演示数据"
    );
    let done_before = crate::domain::settings::get(conn, "demo_seeded")
        .ok()
        .flatten()
        .is_some();
    if done_before {
        anyhow::bail!("演示数据已注入过（settings.demo_seeded 已存在）");
    }

    let now = super::now_ts();
    let mut count = 0usize;

    // 板块：演示自查存在性（按名字查 deleted=0，不存在才插入，色值见 DEMO_BOARDS）——
    // 与默认种子解耦：零板块的新装库也能注入；已存在同名板块则复用（如旧库升级而来）
    let ensure_board = |name: &str, color: &str| -> anyhow::Result<String> {
        if let Ok(id) = conn.query_row(
            "SELECT id FROM boards WHERE name=?1 AND deleted=0",
            [name],
            |r| r.get::<_, String>(0),
        ) {
            return Ok(id);
        }
        let id = super::new_id();
        conn.execute(
            "INSERT INTO boards (id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![
                id,
                name,
                color,
                conn.query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM boards WHERE deleted=0",
                    [],
                    |r| r.get::<_, i64>(0),
                )?,
                now
            ],
        )?;
        Ok(id)
    };
    let prog = ensure_board(DEMO_BOARDS[0].0, DEMO_BOARDS[0].1)?;
    let art = ensure_board(DEMO_BOARDS[1].0, DEMO_BOARDS[1].1)?;
    let level = ensure_board(DEMO_BOARDS[2].0, DEMO_BOARDS[2].1)?;
    let music = ensure_board(DEMO_BOARDS[3].0, DEMO_BOARDS[3].1)?;

    // 待办：(board, title, start_offset, due_offset, done)
    let todos: &[(&str, &str, i64, Option<i64>, bool)] = &[
        (&prog, "玩家控制器手感调优", -2, None, true),
        (&art, "主角行走帧动画 ×8", -2, None, true),
        (&prog, "修复跳跃落点判定 bug", -1, None, true),
        (&level, "第一关草图 → 灰盒", -1, Some(2), false),
        (&prog, "实现存档系统（ResourceSaver）", 0, None, false),
        (&art, "第一关场景氛围图", 0, Some(0), false),
        (&music, "主题曲动机草稿", 0, None, true),
        (&prog, "敌人 AI 状态机", 1, Some(3), false),
        (&level, "灰盒跑通计时测试", 2, None, false),
        (&art, "UI 图标风格稿 ×3", 3, Some(3), false),
        (&music, "环境音素材收集", 4, None, false),
        (&prog, "相机跟随死区优化", -3, None, true),
        (&level, "关卡节奏表 v0.1", -4, None, true),
    ];
    for (bid, title, start, due, done) in todos {
        let done_at = if *done {
            Some(format!("{} 18:00:00", d(*start)))
        } else {
            None
        };
        conn.execute(
            "INSERT INTO todos (id, board_id, title, start_date, due_date, done, done_at, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            rusqlite::params![
                super::new_id(), bid, title, d(*start),
                due.map(|x| d(x)), *done as i64, done_at,
                if *done { "done" } else { "todo" }, now
            ],
        )?;
        count += 1;
    }

    // 随手记：(date_offset, time, text, board)
    let notes: &[(i64, &str, &str, &str)] = &[
        (-4, "11:02", "节奏表的横轴到底是时间还是距离？先用时间试试", &level),
        (-1, "14:20", "灰盒先不做美术，跑节奏最重要", &level),
        (-1, "22:05", "跳跃 bug 根因是 coyote time 和输入缓冲冲突", &prog),
        (0, "09:12", "美术风格还是没收敛：像素和手绘各有参考图，得做个了断", &art),
        (0, "10:30", "主题曲动机哼出来了，转调那里再磨磨", &music),
    ];
    for (off, time, text, bid) in notes {
        conn.execute(
            "INSERT INTO quick_notes (id, date, board_id, content, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![
                super::new_id(), d(*off), bid, text,
                format!("{} {}:00", d(*off), time)
            ],
        )?;
        count += 1;
    }

    // 待决定：(board|null, title, ctx, status, created_offset, resolution, decided_offset)
    let decisions: &[(Option<&str>, &str, &str, &str, i64, Option<&str>, Option<i64>)] = &[
        (Some(&art), "美术风格：像素还是手绘？", "参考图收了一堆但没收敛，两种方向的截图都存了", "pending", -6, None, None),
        (Some(&prog), "存档系统方案选型", "自己序列化 vs 原生方案", "decided", -2, Some("用原生 ResourceSaver，不自己造轮子"), Some(0)),
        (None, "要不要做手机版", "触屏操控会让玩法变形", "dropped", -12, Some("放弃——单机 PC 先跑通，触屏是另一个游戏"), Some(-3)),
        (Some(&level), "第二关 Boss 战做不做", "做 → 工期 +2 周；不做 → 第一章体量偏小", "pending", -1, None, None),
    ];
    for (bid, title, ctx, status, created, resolution, decided) in decisions {
        conn.execute(
            "INSERT INTO decisions (id, board_id, title, context, status, resolution, created_date, decided_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            rusqlite::params![
                super::new_id(), bid, title, ctx, status, resolution,
                d(*created), decided.map(|x| d(x)), now
            ],
        )?;
        count += 1;
    }

    // 里程碑：(board, title, done, date_offset)
    let milestones: &[(&str, &str, bool, i64)] = &[
        (&prog, "核心玩法循环可玩", true, -1),
        (&prog, "存档系统上线", false, 10),
        (&art, "主角全套动画", false, 14),
        (&level, "完成第一章关卡", false, 30),
        (&music, "主题曲定稿", false, 20),
    ];
    for (bid, title, done, off) in milestones {
        conn.execute(
            "INSERT INTO milestones (id, board_id, title, done, done_date, target_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            rusqlite::params![
                super::new_id(), bid, title, *done as i64,
                if *done { Some(d(*off)) } else { None },
                if *done { None } else { Some(d(*off)) },
                now
            ],
        )?;
        count += 1;
    }

    // 日报 B 层
    let reports: &[(i64, &str)] = &[
        (0, "定了存档方案：用原生 ResourceSaver，不自己序列化。主题曲动机成形。\n\n卡点：美术风格必须在本周了断，参考图做减法只留 3 张。"),
        (-1, "跳跃 bug 修完了。根因比想的深：coyote time 和输入缓冲互相吃掉对方的窗口期——这类「两个仁慈机制打架」的问题，以后设计时先排查。"),
        (-2, "行走动画 8 帧磨完了，手感调优也告一段落。明天集中攻跳跃 bug。"),
    ];
    for (off, content) in reports {
        conn.execute(
            "INSERT INTO report_sections (id, period_type, period_key, content, source, created_at, updated_at)
             VALUES (?1, 'day', ?2, ?3, 'ai', ?4, ?4)",
            rusqlite::params![super::new_id(), d(*off), content, now],
        )?;
        count += 1;
    }

    crate::domain::settings::set_internal(conn, "demo_seeded", "1")?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_boards(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM boards WHERE deleted=0", [], |r| r.get(0))
            .unwrap()
    }

    fn has_setting(conn: &Connection, key: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) > 0 FROM settings WHERE key=?1",
            [key],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// 产品拍板：新装不再预置游戏板块（回归全自定义）——
    /// ensure_default_boards 只写 seed_version 标记，库内零板块
    #[test]
    fn default_seed_marks_version_without_boards() {
        let conn = crate::db::test_conn();
        assert_eq!(live_boards(&conn), 0);
        ensure_default_boards(&conn).unwrap();
        assert_eq!(live_boards(&conn), 0); // 默认板块留空
        assert!(has_setting(&conn, "seed_version")); // 幂等标记照写
        ensure_default_boards(&conn).unwrap(); // 二次调用幂等
        assert_eq!(live_boards(&conn), 0);
    }

    /// demo 解耦：零板块的新装库直接注入——四个演示板块由 demo 自查插入
    #[test]
    fn demo_seed_self_provides_boards_on_blank_db() {
        let conn = crate::db::test_conn();
        assert_eq!(live_boards(&conn), 0); // 默认种子已留空的前提
        let n = seed_demo_data(&conn).unwrap();
        assert!(n > 0);
        assert_eq!(live_boards(&conn), 4); // 程序 / 美术 / 关卡 / 音乐
        assert!(has_setting(&conn, "demo_seeded"));
        // 重复注入防护不变
        assert!(seed_demo_data(&conn).is_err());
        assert_eq!(live_boards(&conn), 4);
    }

    /// demo 解耦：同名板块已存在（用户自建或旧库升级）则复用，不重复插板块
    #[test]
    fn demo_seed_reuses_existing_board() {
        let conn = crate::db::test_conn();
        let existing = crate::domain::boards::create(&crate::db::context(&conn), "程序", "#000000").unwrap();
        seed_demo_data(&conn).unwrap();
        assert_eq!(live_boards(&conn), 4); // 复用而非另插
        let prog_todos: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM todos WHERE deleted=0 AND board_id=?1",
                [&existing.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(prog_todos > 0); // 演示待办挂到既有板块 id 上
    }
}
