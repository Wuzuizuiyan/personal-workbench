//! Windows 凭据目录 ACL（宿主责任，Node 只接受 `--auth-dir-acl-ready` 声明）。
//!
//! 规则（pi-runtime-contract §9.4）：
//! - auth-dir / auth.json 逐级 canonicalize，任一分量带 reparse point（junction/symlink）即拒绝；
//! - ACL 必须关闭继承，Allow 项只有当前用户 SID + SYSTEM + Administrators；
//! - 校验通过后才允许向 Node 传 `--auth-dir-acl-ready`。
//!
//! 实现只做两件事：`icacls` 收紧 + PowerShell `Get-Acl` 复核。DSH 测试环境可能禁止改 ACL，
//! 因此单元测试只验证路径/reparse 纯逻辑；真实收紧在安装态由主 agent 验收。

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

pub const SYSTEM_SID: &str = "S-1-5-18";
pub const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

/// 逐级检查已存在的路径分量是否含 reparse point（junction/symlink/mount point）。
pub fn has_reparse_component(path: &Path) -> anyhow::Result<bool> {
    let mut cur = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir()?
    };
    for comp in path.components() {
        cur.push(comp.as_os_str());
        let Ok(meta) = std::fs::symlink_metadata(&cur) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            return Ok(true);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(windows)]
fn current_user_sid() -> anyhow::Result<String> {
    let out = hidden_command("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()?;
    if !out.status.success() {
        return Err(anyhow::anyhow!(
            "读取当前用户 SID 失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let sid = text
        .split(',')
        .map(|s| s.trim().trim_matches('"'))
        .find(|s| s.starts_with("S-1-5-21-") || s.starts_with("S-1-12-"))
        .ok_or_else(|| anyhow::anyhow!("whoami 输出中未找到当前用户 SID: {text}"))?;
    Ok(sid.to_string())
}

/// 收紧 auth-dir ACL：关闭继承，仅当前用户 + SYSTEM + Administrators。
#[cfg(windows)]
pub fn harden_dir(dir: &Path) -> anyhow::Result<()> {
    let sid = current_user_sid()?;
    let status = hidden_command("icacls")
        .arg(dir)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("*{sid}:(OI)(CI)F"))
        .arg(format!("*{SYSTEM_SID}:(OI)(CI)F"))
        .arg(format!("*{ADMINISTRATORS_SID}:(OI)(CI)F"))
        .status()?;
    if !status.success() {
        return Err(anyhow::anyhow!(
            "icacls 收紧凭据目录失败（{}），请检查权限",
            dir.display()
        ));
    }
    Ok(())
}

#[cfg(windows)]
#[derive(Debug, serde::Deserialize)]
struct AclRule {
    sid: String,
    #[serde(rename = "type")]
    kind: String,
    inherited: bool,
    #[serde(default)]
    rights: String,
}

#[cfg(windows)]
#[derive(Debug, serde::Deserialize)]
struct AclSnapshot {
    protected: Option<bool>,
    rules: Vec<AclRule>,
}

/// 复核目录 ACL：继承关闭；Allow 主体只允许当前用户 / SYSTEM / Administrators。
#[cfg(windows)]
pub fn verify_dir(dir: &Path) -> anyhow::Result<()> {
    let snap = acl_snapshot(dir)?;
    check_snapshot(&snap, false)
}

#[cfg(unix)]
pub fn verify_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir)?;
    anyhow::ensure!(meta.is_dir() && meta.uid() == std::fs::metadata("/proc/self")?.uid()
        && meta.mode() & 0o077 == 0, "凭据目录须为本用户私有目录");
    Ok(())
}

/// 复核文件 ACL（auth.json）：允许继承（来自已保护的父目录），但不得有额外主体/Deny。
#[cfg(windows)]
fn verify_file(file: &Path) -> anyhow::Result<()> {
    let snap = acl_snapshot(file)?;
    check_snapshot(&snap, true)
}

#[cfg(windows)]
fn acl_snapshot(path: &Path) -> anyhow::Result<AclSnapshot> {
    let escaped = path.display().to_string().replace('\'', "''");
    // Windows PowerShell 5.1 不能继承 PS7 的 PSModulePath（会重复加载 Security 类型）。
    // 绝对系统入口优先；只对该子进程移除 PSModulePath，不改父进程/全局环境。
    let system_ps = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .map(|p| p.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|p| p.is_file());
    let program = system_ps
        .as_deref()
        .unwrap_or_else(|| Path::new("powershell"));
    let script = format!(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $OutputEncoding=[Console]::OutputEncoding; try {{ $a=Get-Acl -LiteralPath '{escaped}' -ErrorAction Stop; if ($null -eq $a) {{ throw 'Get-Acl returned null' }}; $rules=@($a.Access | ForEach-Object {{ $sid=$_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value; [pscustomobject]@{{sid=$sid; type=$_.AccessControlType.ToString(); inherited=$_.IsInherited; rights=$_.FileSystemRights.ToString()}} }}); [pscustomobject]@{{protected=$a.AreAccessRulesProtected; rules=$rules}} | ConvertTo-Json -Compress -Depth 4 }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let out = hidden_command(program)
        .env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()?;
    if !out.status.success() {
        return Err(anyhow::anyhow!(
            "读取凭据路径 ACL 失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| anyhow::anyhow!("ACL 输出解析失败: {e}"))
}

#[cfg(windows)]
fn check_snapshot(snap: &AclSnapshot, allow_inherited: bool) -> anyhow::Result<()> {
    let user = current_user_sid()?;
    if snap.rules.is_empty() {
        return Err(anyhow::anyhow!(
            "凭据路径 ACL 为空/NULL DACL（无法证明仅本人可读写）"
        ));
    }
    if !snap.protected.unwrap_or(false) && !allow_inherited {
        return Err(anyhow::anyhow!("凭据目录 ACL 仍继承父目录（未关闭继承）"));
    }
    let mut user_has_access = false;
    for rule in &snap.rules {
        if rule.inherited && !allow_inherited {
            return Err(anyhow::anyhow!("凭据目录 ACL 仍含继承项"));
        }
        let allowed = rule.sid == user
            || rule.sid == SYSTEM_SID
            || rule.sid == ADMINISTRATORS_SID;
        if !allowed {
            return Err(anyhow::anyhow!(
                "凭据目录 ACL 含额外主体 {}（只允许当前用户/SYSTEM/Administrators）",
                rule.sid
            ));
        }
        if rule.kind != "Allow" {
            return Err(anyhow::anyhow!("凭据目录 ACL 含非 Allow 项（{}）", rule.kind));
        }
        if rule.rights.trim().is_empty() {
            return Err(anyhow::anyhow!(
                "凭据目录 ACL 主体 {} 的访问权限为空/不可识别",
                rule.sid
            ));
        }
        if rule.sid == user && rights_allow_file_lifecycle(&rule.rights, !allow_inherited) {
            user_has_access = true;
        }
    }
    if !user_has_access {
        return Err(anyhow::anyhow!(
            "凭据路径缺少当前用户的有效读写/原子替换权限"
        ));
    }
    Ok(())
}

/// `Modify/FullControl` 覆盖读写；目录替换还需要 Delete。
/// 文本来自 PowerShell `FileSystemRights.ToString()`（大小写/逗号空间不作假设）。
#[cfg(windows)]
fn rights_allow_file_lifecycle(rights: &str, is_dir: bool) -> bool {
    let r = rights.to_ascii_lowercase();
    let full = r.contains("fullcontrol") || r.contains("modify");
    let write = r.contains("write") || r.contains("append");
    let read = r.contains("read");
    let delete = r.contains("delete");
    if is_dir {
        full || (write && read && delete)
    } else {
        full || (write && read)
    }
}

/// 创建并收紧 auth-dir；返回前已完成 reparse/ACL 复核。
/// 失败即中止启动，绝不回退到「目录在用户目录下」之类弱判断。
pub fn ensure_secure_auth_dir(dir: &Path) -> anyhow::Result<()> {
    // 先检查已存在的父层/路径分量，再创建：绝不先 create_dir_all 沿 junction 写外部目录。
    if has_reparse_component(dir)? {
        return Err(anyhow::anyhow!(
            "凭据目录路径含 junction/symlink，拒绝使用: {}",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        verify_dir(dir)?;
    }
    #[cfg(windows)]
    std::fs::create_dir_all(dir)?;
    if has_reparse_component(dir)? {
        return Err(anyhow::anyhow!(
            "凭据目录创建后路径含 junction/symlink，拒绝使用: {}",
            dir.display()
        ));
    }
    #[cfg(windows)]
    {
        // DSH/CI 可能禁止改 ACL：仅测试构建允许显式跳过（生产编译无此分支）。
        #[cfg(test)]
        if std::env::var("WORKBENCH_PI_TEST_SKIP_ACL").as_deref() == Ok("1") {
            return Ok(());
        }
        harden_dir(dir)?;
        verify_dir(dir)?;
    }
    Ok(())
}

/// auth.json 存在时同 ACL 复核；不存在则以目录 ACL 为准（同目录临时文件继承）。
pub fn verify_auth_file(dir: &Path, auth_file: &Path) -> anyhow::Result<()> {
    #[cfg(test)]
    if std::env::var("WORKBENCH_PI_TEST_SKIP_ACL").as_deref() == Ok("1") {
        return Ok(());
    }
    if has_reparse_component(auth_file)? {
        return Err(anyhow::anyhow!(
            "auth.json 是 junction/symlink，拒绝使用: {}",
            auth_file.display()
        ));
    }
    if auth_file.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            verify_dir(dir)?;
            let meta = std::fs::symlink_metadata(auth_file)?;
            anyhow::ensure!(meta.is_file() && meta.uid() == std::fs::metadata(dir)?.uid()
                && meta.mode() & 0o077 == 0, "凭据文件须仅本用户可读写");
        }
        #[cfg(windows)]
        {
            // 父目录必须已关闭继承；文件本身允许继承自该目录，但不得有额外主体。
            verify_dir(dir)?;
            verify_file(auth_file)?;
        }
    } else {
        verify_dir(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reparse_check_accepts_plain_temp_dir() {
        let tmp = tempfile::TempDir::new().unwrap();
        let inside = tmp.path().join("auth");
        std::fs::create_dir_all(&inside).unwrap();
        assert!(!has_reparse_component(&inside).unwrap());
    }

    #[test]
    fn acl_verifier_actually_rejects_extra_sid_and_deny() {
        #[cfg(windows)]
        {
            // 额外主体：调用真实 check_snapshot，而不是只断言数据里存在 SID。
            let extra: AclSnapshot = serde_json::from_str(
                r#"{"protected":true,"rules":[{"sid":"S-1-5-21-1","type":"Allow","inherited":false,"rights":"FullControl"},
                    {"sid":"S-1-5-32-545","type":"Allow","inherited":false,"rights":"Read"}]}"#,
            )
            .unwrap();
            assert!(check_snapshot(&extra, false).is_err());
            // 文件复核允许继承，但额外主体/Deny 仍拒绝。
            let extra_file: AclSnapshot = serde_json::from_str(
                r#"{"protected":false,"rules":[{"sid":"S-1-1-0","type":"Allow","inherited":true,"rights":"Read"}]}"#,
            )
            .unwrap();
            assert!(check_snapshot(&extra_file, true).is_err());
            let inherited_ok: AclSnapshot = serde_json::from_value(serde_json::json!({
                "protected": false,
                "rules": [{"sid": current_user_sid().unwrap(), "type": "Allow", "inherited": true, "rights": "Modify, Synchronize"}]
            }))
            .unwrap();
            assert!(check_snapshot(&inherited_ok, true).is_ok(), "文件应允许受保护目录的继承项");
            let deny: AclSnapshot = serde_json::from_str(
                r#"{"protected":true,"rules":[{"sid":"S-1-5-18","type":"Deny","inherited":false,"rights":"FullControl"}]}"#,
            )
            .unwrap();
            assert!(check_snapshot(&deny, false).is_err());
            // 空/NULL DACL 不得放行
            let empty: AclSnapshot = serde_json::from_str(r#"{"protected":true,"rules":[]}"#).unwrap();
            assert!(check_snapshot(&empty, false).is_err());
            // 只有 SYSTEM/Admin，没有当前用户有效项
            let no_user: AclSnapshot = serde_json::from_str(
                r#"{"protected":true,"rules":[{"sid":"S-1-5-18","type":"Allow","inherited":false,"rights":"FullControl"}]}"#,
            )
            .unwrap();
            assert!(check_snapshot(&no_user, false).is_err());
            // 当前用户仅有 Read，不足原子替换/写
            let me = current_user_sid().unwrap();
            let insufficient: AclSnapshot = serde_json::from_value(serde_json::json!({
                "protected": true,
                "rules": [{"sid": me, "type": "Allow", "inherited": false, "rights": "Read"}]
            }))
            .unwrap();
            assert!(check_snapshot(&insufficient, false).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn acl_snapshot_reads_temp_dir_with_clean_psmodulepath() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("auth");
        std::fs::create_dir_all(&dir).unwrap();
        let snap = acl_snapshot(&dir).expect("Get-Acl 必须成功而不是空 DACL");
        assert!(!snap.rules.is_empty(), "不得再把失败误报为空 ACL");
        assert!(!check_snapshot(&snap, false).is_ok(), "继承目录应被 verifier 拒绝");
    }
    /// 真实 ACL 收紧/复核（默认忽略；安装/安全验收手动执行）。DSH 沙箱可能拒绝改 ACL，
    /// 失败即如实报错，不冒充已保护。
    #[test]
    #[ignore]
    fn real_acl_harden_and_verify() {
        let tmp = tempfile::TempDir::new().unwrap();
        let auth = tmp.path().join("auth");
        ensure_secure_auth_dir(&auth).unwrap();
        verify_dir(&auth).unwrap();
        std::fs::write(auth.join("auth.json"), b"{}").unwrap();
        verify_auth_file(&auth, &auth.join("auth.json")).unwrap();
    }
}
