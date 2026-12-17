//! API 密钥存取（BYOK 第 2 步 S2）：密钥只进 OS 凭据管理器（Windows = 凭据管理器，
//! 经 keyring 4 的 `v1` 模式落平台原生存储），库里只存引用串 `keyring:<agent_id>:api_key`。
//!
//! **命名规范（唯一事实源，别处只引用）**
//! | 项 | 值 |
//! |---|---|
//! | service（存储名） | `com.workbench.app` |
//! | account（凭据条目名） | `<agent_id>:api_key`（见 [`agent_account`]） |
//! | config_json 引用串 | `keyring:<agent_id>:api_key`（解析在 `agents/http_api.rs`） |
//!
//! Windows 凭据管理器里的落点（2026-10-15 真机 `cmdkey /list` 实测）：
//! `LegacyGeneric:target=<agent_id>:api_key.com.workbench.app`，用户名 = `<agent_id>:api_key`
//! ——即 Windows 侧 target 名为 `<account>.<service>`（拼接由平台存储决定，本模块只给两段）。
//!
//! **纪律（agent-harness.md §4 / §9）**：密钥永不落 SQLite、永不进日志、永不经 MCP
//! 下发——settings 表同理（会被 JSON 导出 + 滚动备份 + MCP 进程读到）。取不到密钥就
//! 失败并写明缺哪个 key，**不做静默降级**（不回落环境变量、不回落空串）。
//!
//! 测试策略：真实凭据管理器不进单测——单测经 [`SecretStore`] 传内存假实现（`#[cfg(test)]`），
//! keyring 读写行为由 `tests/secrets_keyring.rs` 集成测试（独立进程、真机真写并自清理）与
//! GUI 手测覆盖。

use std::sync::OnceLock;
#[cfg(test)]
use std::sync::Mutex;
#[cfg(test)]
use std::collections::HashMap;

/// keyring service 名（命名规范表，见模块头）。
pub const SERVICE: &str = "com.workbench.app";

/// API 密钥的 key_name（引用串与 account 的第二段）。
pub const API_KEY_NAME: &str = "api_key";

/// 凭据条目名：`<agent_id>:api_key`（命名规范表，见模块头）。
/// key_name 固定为 [`API_KEY_NAME`]；引用串里若写了别的 key_name，由解析侧（http_api）
/// 拼好整段 account 后经 [`SecretStore`] 直接取（本模块只认 account，不认引用串语义）。
pub fn agent_account(agent_id: &str) -> String {
    account_of(agent_id, API_KEY_NAME)
}

/// account 拼接（`<agent_id>:<key_name>`）：引用串驱动路径与固定路径共用一份命名拼法。
pub fn account_of(agent_id: &str, key_name: &str) -> String {
    format!("{agent_id}:{key_name}")
}

/// 平台凭据存储的薄封装：一处收口 service/account 命名与错误语义。
///
/// `get` 的两种「无值」语义区分（调用方据此给不同的话）：条目不存在 → `Ok(None)`（还没配）；
/// 凭据管理器读不到 → `Err`（取不到就失败并写明原因，不静默降级）。
pub trait SecretStore: Send + Sync {
    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()>;
    fn get(&self, account: &str) -> anyhow::Result<Option<String>>;
    fn delete(&self, account: &str) -> anyhow::Result<()>;
    fn has(&self, account: &str) -> anyhow::Result<bool>;
}

/// keyring `v1` 的 `Connection` 封装：每次操作现取条目（凭据管理器本身是外部存储，
/// 不缓存明文）。
pub struct KeyringStore;

impl KeyringStore {
    pub fn new() -> Self {
        KeyringStore
    }

    fn entry(account: &str) -> anyhow::Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, account).map_err(|e| {
            anyhow::anyhow!(
                "OS 凭据管理器不可用（service={SERVICE}，account={account}）：{e}；\
                 密钥必须存进系统凭据库，本工具不提供明文兜底"
            )
        })
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 读失败（凭据管理器不可用 / 条目损坏）→ 取不到就失败，文本写明具体条目。
fn read_error(account: &str, e: keyring::Error) -> anyhow::Error {
    anyhow::anyhow!("读取凭据失败（{SERVICE} / {account}）：{e}")
}

fn write_error(account: &str, e: keyring::Error) -> anyhow::Error {
    anyhow::anyhow!("写入凭据失败（{SERVICE} / {account}）：{e}")
}

impl SecretStore for KeyringStore {
    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()> {
        Self::entry(account)?
            .set_password(secret)
            .map_err(|e| write_error(account, e))
    }

    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        match Self::entry(account)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(read_error(account, e)),
        }
    }

    /// 幂等：条目本来就不存在（NoEntry）视作清除成功——GUI「清除」对未配置项不报错。
    fn delete(&self, account: &str) -> anyhow::Result<()> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(anyhow::anyhow!("删除凭据失败（{SERVICE} / {account}）：{e}")),
        }
    }

    fn has(&self, account: &str) -> anyhow::Result<bool> {
        Ok(self.get(account)?.is_some())
    }
}

/// 进程级存储槽：生产恒为系统凭据器；`cfg(test)` 下收窄为内存假实现（见 [`MemoryStore`]）。
/// 用进程级而非传参，是为了让既有的无状态调用点（`http_api` 密钥解析）不必层层携带存储句柄。
#[cfg(test)]
type StoreSlot = MemoryStore;
#[cfg(not(test))]
type StoreSlot = Box<dyn SecretStore>;
static STORE: OnceLock<StoreSlot> = OnceLock::new();

#[cfg(not(test))]
fn init_store() -> StoreSlot {
    Box::new(KeyringStore::new())
}

#[cfg(test)]
fn init_store() -> StoreSlot {
    MemoryStore::default()
}

/// 默认存储（首次调用时初始化为系统凭据管理器；cargo test 下为内存假实现）。
#[cfg(test)]
pub fn store() -> &'static MemoryStore {
    STORE.get_or_init(init_store)
}

#[cfg(not(test))]
pub fn store() -> &'static dyn SecretStore {
    STORE.get_or_init(init_store).as_ref()
}

/// agent API 密钥：写入（密钥值只经此函数进凭据管理器，调用方不得回显/落库）。
pub fn set_api_key(agent_id: &str, key: &str) -> anyhow::Result<()> {
    store().set(&agent_account(agent_id), key)
}

/// agent API 密钥：读取（`None` = 尚未配置；凭据管理器不可用 = Err，取不到就失败）。
pub fn get_api_key(agent_id: &str) -> anyhow::Result<Option<String>> {
    store().get(&agent_account(agent_id))
}

/// agent API 密钥：是否已配置（GUI 只拿布尔，不下发明文）。
pub fn has_api_key(agent_id: &str) -> anyhow::Result<bool> {
    store().has(&agent_account(agent_id))
}

/// agent API 密钥：清除（幂等，未配置也成功）。
pub fn clear_api_key(agent_id: &str) -> anyhow::Result<()> {
    store().delete(&agent_account(agent_id))
}

/// GUI 写入前的配置面校验：agent_id 决定 keyring account，空串会写到所有人的同一个条目上。
pub fn validate_agent_id(agent_id: &str) -> anyhow::Result<()> {
    if agent_id.trim().is_empty() {
        return Err(super::validation("agent_id 不能为空"));
    }
    Ok(())
}

/// GUI 写入前的配置面校验：空密钥拒绝（清空走 [`clear_api_key`]，不靠写空串）。
pub fn validate_key(key: &str) -> anyhow::Result<()> {
    if key.trim().is_empty() {
        return Err(super::validation("API 密钥不能为空（清除请用「清除密钥」）"));
    }
    Ok(())
}

/// 单测用内存假存储：验证「先写后读、清除后无值、幂等清除」的封装语义。
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryStore(pub Mutex<HashMap<String, String>>);

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(account.into(), secret.into());
        Ok(())
    }
    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }
    fn delete(&self, account: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
    fn has(&self, account: &str) -> anyhow::Result<bool> {
        Ok(self.0.lock().unwrap().contains_key(account))
    }
}

/// 单测入口：进程级假存储（首个调用者初始化；全测试进程共用一份）。
/// **测试全程只用这一份假存储**——否则不同用例的密钥串会落在真机凭据管理器上
/// （真实 keyring 行为由 `tests/secrets_keyring.rs` 集成测试覆盖，那里是独立进程）。
#[cfg(test)]
pub(crate) fn fake_store() -> &'static MemoryStore {
    STORE.get_or_init(init_store)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 凭据管理器不可用：读/写/查状态都要报错，不静默当成「没配」。
    struct BrokenStore;

    impl SecretStore for BrokenStore {
        fn set(&self, _account: &str, _secret: &str) -> anyhow::Result<()> {
            anyhow::bail!("凭据管理器不可用")
        }
        fn get(&self, _account: &str) -> anyhow::Result<Option<String>> {
            anyhow::bail!("凭据管理器不可用")
        }
        fn delete(&self, _account: &str) -> anyhow::Result<()> {
            anyhow::bail!("凭据管理器不可用")
        }
        fn has(&self, _account: &str) -> anyhow::Result<bool> {
            anyhow::bail!("凭据管理器不可用")
        }
    }

    #[test]
    fn naming_and_validation() {
        assert_eq!(SERVICE, "com.workbench.app");
        assert_eq!(agent_account("agt-1"), "agt-1:api_key");
        assert!(validate_agent_id("agt-1").is_ok());
        assert!(validate_agent_id("  ").is_err());
        assert!(validate_key("sk-x").is_ok());
        assert!(validate_key("\t ").is_err());
    }

    #[test]
    fn store_roundtrip_and_idempotent_clear() {
        let store = fake_store();
        assert_eq!(store.get("local-a:api_key").unwrap(), None);
        assert!(!store.has("local-a:api_key").unwrap());

        store.set("local-a:api_key", "sk-secret").unwrap();
        assert_eq!(store.get("local-a:api_key").unwrap().as_deref(), Some("sk-secret"));
        assert!(store.has("local-a:api_key").unwrap());
        // 不同 agent 互不串条目
        assert_eq!(store.get("local-b:api_key").unwrap(), None);

        store.delete("local-a:api_key").unwrap();
        assert_eq!(store.get("local-a:api_key").unwrap(), None);
        store.delete("local-a:api_key").unwrap(); // 幂等：未配置再清一次不报错
    }

    #[test]
    fn broken_store_fails_loudly() {
        let s = BrokenStore;
        assert!(s.set("a:api_key", "k").is_err());
        assert!(s.get("a:api_key").is_err());
        assert!(s.has("a:api_key").is_err());
        assert!(s.delete("a:api_key").is_err());
    }

    /// 模块级函数（生产调用面）走完整链路：命名拼接 + 进程级存储 + 幂等清除。
    /// 用例间用互不相同的 agent_id，避免共用一份进程级假存储时互相踩条目。
    #[test]
    fn module_level_api_uses_installed_store() {
        assert!(!has_api_key("roundtrip-agent").unwrap());
        set_api_key("roundtrip-agent", "sk-module").unwrap();
        assert!(has_api_key("roundtrip-agent").unwrap());
        assert_eq!(
            get_api_key("roundtrip-agent").unwrap().as_deref(),
            Some("sk-module")
        );
        clear_api_key("roundtrip-agent").unwrap();
        assert!(!has_api_key("roundtrip-agent").unwrap());
        clear_api_key("roundtrip-agent").unwrap(); // 幂等
    }
}
