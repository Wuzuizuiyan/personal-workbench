//! 真机 keyring 集成测试（BYOK S2）：**真实写入 OS 凭据管理器**并自清理。
//!
//! 为什么单列一个集成测试而非 `#[cfg(test)]` 单测：`domain::secrets` 的单测走内存假存储
//! （单测进程里进程级存储被收窄为假实现），而本条要验证的是**真实 keyring 后端**——
//! 集成测试是独立进程、链接的是未开 `cfg(test)` 的库，`secrets` 的进程级存储即系统凭据器。
//!
//! 纪律：账号名带进程号 + 随机后缀（不碰真实 agent 条目），用例末尾显式清除；
//! 凭据管理器不可用（非 Windows / 锁定会话）时**跳过并打印原因**，不把环境问题记成失败。
//!
//! 运行：`cd app/src-tauri && cargo test --test secrets_keyring -- --nocapture`

use workbench_lib::domain::secrets;

#[test]
fn real_keyring_roundtrip() {
    let agent_id = format!("integration-keyring-{}-{}", std::process::id(), rand_suffix());
    let account = secrets::agent_account(&agent_id);

    // 凭据管理器是否可用：不可用即跳过（环境问题 ≠ 代码问题）
    if let Err(e) = secrets::has_api_key(&agent_id) {
        eprintln!("跳过：OS 凭据管理器不可用（{e:#}）");
        return;
    }
    assert!(!secrets::has_api_key(&agent_id).unwrap(), "测试账号不该已存在：{account}");

    // 写 → 读 → 换值 → 清，全程断言真实后端
    let outcome = (|| -> anyhow::Result<()> {
        secrets::set_api_key(&agent_id, "sk-integration-0001")?;
        assert!(secrets::has_api_key(&agent_id)?, "写入后应报告已配置");
        assert_eq!(
            secrets::get_api_key(&agent_id)?.as_deref(),
            Some("sk-integration-0001"),
            "读回的密钥应与写入一致"
        );

        // 覆盖写：同一 account 换值（改密钥路径）
        secrets::set_api_key(&agent_id, "sk-integration-0002")?;
        assert_eq!(
            secrets::get_api_key(&agent_id)?.as_deref(),
            Some("sk-integration-0002")
        );

        // 清除 → 条目消失；再清一次幂等
        secrets::clear_api_key(&agent_id)?;
        assert!(!secrets::has_api_key(&agent_id)?, "清除后不应再报告已配置");
        assert_eq!(secrets::get_api_key(&agent_id)?, None, "清除后应读不到值");
        secrets::clear_api_key(&agent_id)?;
        Ok(())
    })();

    // 无论断言是否失败，都尽力清掉测试条目（不留凭据管理器垃圾）
    let _ = secrets::clear_api_key(&agent_id);
    outcome.expect("真实 keyring 写读清流程");
    eprintln!("真实 keyring 写读清流程通过（account 已清理：{account}）");
}

/// 账号后缀：时间戳 + 进程号派生（不引 rand 依赖；测试条目只活几毫秒）。
fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}
