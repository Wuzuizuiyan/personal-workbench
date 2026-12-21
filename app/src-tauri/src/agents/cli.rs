//! 本地 CLI 适配器（设计文档 §5.2 的拍板实现）：目标 agent = kimi CLI。
//!
//! - prompt 走任务文件：完整 prompt 落盘 task.md（Windows 命令行长度限制），
//!   实际命令行只传短指令「阅读并执行任务文件 …\task.md 中的指令，…不要提交 task.md 本身」；
//!   `args_template` 里的 `{{prompt_ref}}` 替换为该短指令、`{{task_id}}` 替换为任务 id。
//!   task.md 落盘位置：worktree 隔离时随 cwd（一次性分支内）；直跑主仓时落仓外
//!   `{repo}-runs\{task_id}\task.md`（评审 中#2：主仓根不留临时文件、按任务隔离）。
//! - worktree 隔离（config `worktree`，缺省 true——设计约定：安全默认、隔离优先；
//!   直跑主仓须显式 `worktree: false`）：派发时
//!   `git worktree add {repo}-runs\{task_id}\wt -b agent\{task_id 前 8 位}`（worktree 在 repo 外）；
//!   显式关闭时 cwd = `repo_path`，直接操作仓库。
//! - stdout/stderr 重定向到任务目录文件：stdout 是结果，stderr 是进度噪音（§5.1 拍板）。
//! - 超时由 hub 判定（适配器不管）；hub 判超时后调 `kill` → `taskkill /PID <pid> /T /F` 杀进程树。
//! - Windows npm 安装形态无 .exe（只有 `kimi.cmd` shim；CreateProcess 按 PATH 只补 `.exe`，
//!   不解析 `.cmd`）：白名单裸名直传 spawn 失败（NotFound）→ 回落 `cmd /c <name> ...args` 再试；
//!   先校验后兜底、白名单语义不变，绝对路径不回落（§9 可执行面不扩大）。
//! - `fetch_result` = stdout 尾部截断 64KB（带截断标记）+ worktree 模式附加分支名/路径与
//!   `git diff --stat`；产出是纯文本数据，调用方不得解析执行为指令（§9）。

use super::{
    AdapterConfig, AgentAdapter, AgentCard, ChatEnvelope, ChatMessage, ChatReply, HarnessError,
    RunState, TaskEnvelope, TaskHandle,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tokio::process::Child;

/// fetch_result 的 stdout 截断上限（开放问题 #4 的 64KB 收敛）。
const MAX_RESULT_BYTES: usize = 64 * 1024;
/// 失败信息里附带的 stderr 尾部大小（进度噪音只留线索，不回填全文）。
const STDERR_TAIL_BYTES: usize = 2 * 1024;

/// 默认仓库探测（评审 高#1：机器特定路径不硬编码进二进制）：exe 祖先逐级找 `.git`。
/// 开发态（target/debug 下）可探到本仓；打包安装探不到 → None（此时靠
/// settings `agent.default_repo`，解析链见 scheduler::inject_default_repo）。
pub(crate) fn probe_repo_from_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// command 白名单可执行名（§9：dispatch 前校验，防 config 被改成任意命令）。
/// 绝对路径不受白名单限制（spawn 失败会给清晰 IO 错误）；含空格/相对路径一律拒绝。
const COMMAND_WHITELIST: &[&str] = &[
    "kimi", "kimi.exe",
    "node", "node.exe",
    "claude", "claude.exe",
    "codex", "codex.exe",
];

/// 测试专用假裸名：仅单测可见（生产二进制不含），避免单测依赖「机器恰好没装某 CLI」。
#[cfg(test)]
const TEST_COMMAND_WHITELIST: &[&str] = &["fakecli", "fakecli.exe"];

#[cfg(test)]
fn test_whitelist_contains(command: &str) -> bool {
    TEST_COMMAND_WHITELIST.contains(&command)
}

#[cfg(not(test))]
fn test_whitelist_contains(command: &str) -> bool {
    let _ = command;
    false
}

/// command 是否为白名单裸名形态（无路径分隔符/盘符）——这类名字 Windows 下可能只有
/// npm 安装的 .cmd shim，直传 spawn 会 NotFound，需要 cmd /c 兜底（validate_command 的
/// 路径判定同口径：含 `/` `\` `:` 一律视为路径）。
fn is_bare_command(command: &str) -> bool {
    !command.contains('/') && !command.contains('\\') && !command.contains(':')
}

fn validate_command(command: &str) -> Result<(), HarnessError> {
    if command.is_empty() {
        return Err(HarnessError::config("command 不能为空"));
    }
    let looks_like_path =
        command.contains('/') || command.contains('\\') || command.contains(':');
    if looks_like_path {
        // 绝对路径放行（Windows 盘符/UNC 前缀，或 Unix 风格根路径；spawn 时给清晰 IO 错误）
        if Path::new(command).is_absolute() || command.starts_with('/') {
            return Ok(());
        }
        return Err(HarnessError::config(format!(
            "command 必须是绝对路径或白名单可执行名: {command}"
        )));
    }
    if COMMAND_WHITELIST.contains(&command) || test_whitelist_contains(command) {
        Ok(())
    } else {
        Err(HarnessError::config(format!(
            "command 不在白名单: {command}（允许 {:?} 或绝对路径）",
            COMMAND_WHITELIST
        )))
    }
}

#[derive(Debug, Clone)]
struct CliConfig {
    command: String,
    args_template: Vec<String>,
    worktree: bool,
    /// repo_path 不再兜机器特定默认（评审 高#1）：config_json 缺省时为 None，
    /// hub 在派发前经 settings.agent.default_repo / exe 探测注入；仍无则
    /// require_repo 给清晰 config 错误。card() 不消费 repo，不受缺省影响。
    repo_path: Option<PathBuf>,
}

impl CliConfig {
    fn parse(cfg: &AdapterConfig) -> Result<Self, HarnessError> {
        let obj = cfg
            .as_object()
            .ok_or_else(|| HarnessError::config("config_json 必须是 JSON 对象"))?;
        let command = obj
            .get("command")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("kimi")
            .to_string();
        let args_template = obj
            .get("args_template")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(Into::into)
                    .collect()
            })
            .unwrap_or_else(|| vec!["-p".into(), "{{prompt_ref}}".into()]);
        // 缺省 true（设计约定：安全默认、隔离优先）——config 缺
        // worktree 字段时默认隔离，直跑主仓必须显式 worktree=false
        let worktree = obj
            .get("worktree")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let repo_path = obj
            .get("repo_path")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Ok(CliConfig { command, args_template, worktree, repo_path })
    }

    /// 取已解析的 repo_path；缺省给清晰 config 错误（失败点响在派发前，不静默写错路径）。
    fn require_repo(&self) -> Result<&Path, HarnessError> {
        self.repo_path.as_deref().ok_or_else(|| {
            HarnessError::config(
                "未配置 repo_path（在 agent config 中显式指定，或在设置页配置 agent.default_repo）",
            )
        })
    }

    /// 任务运行目录：{repo}-runs\{task_id}\。
    fn runs_base(repo: &Path) -> PathBuf {
        PathBuf::from(format!("{}-runs", repo.display()))
    }
}

/// TaskHandle 的内部结构（JSON 编码进不透明句柄；hub 只透传不理解）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CliHandle {
    pid: u32,
    work_dir: String,
    branch: Option<String>,
    stdout_path: String,
    stderr_path: String,
    worktree: bool,
}

impl CliHandle {
    fn parse(handle: &TaskHandle) -> Result<Self, HarnessError> {
        serde_json::from_str(&handle.0)
            .map_err(|e| HarnessError::permanent(format!("无法解析 TaskHandle: {e}")))
    }
}

/// worktree 分支名：agent/ + task_id 前 8 位（task_id 为 uuid，恒可截断）。
fn branch_name(task_id: &str) -> String {
    format!("agent/{}", &task_id[..task_id.len().min(8)])
}

/// 会话 worktree 计划（V5 S6）：目录 {repo}-runs\session-<会话 id 前 8 位>\wt、
/// 分支 agent/<前 8 位>。纯推导（config + session_id，不读库）——hub 首轮派发前
/// ensure_worktree + 回填 sessions.worktree_dir/branch；适配器按同一路径自行复用
/// （幂等口径与任务 worktree 相同：见到 .git 即视为已建成）。
pub(crate) struct SessionWorktreePlan {
    pub repo: PathBuf,
    pub dir: PathBuf,
    pub branch: String,
}

pub(crate) fn plan_session_worktree(
    cfg: &AdapterConfig,
    session_id: &str,
) -> Result<SessionWorktreePlan, HarnessError> {
    let c = CliConfig::parse(cfg)?;
    let repo = c.require_repo()?;
    let short = &session_id[..session_id.len().min(8)];
    Ok(SessionWorktreePlan {
        repo: repo.to_path_buf(),
        dir: CliConfig::runs_base(repo).join(format!("session-{short}")).join("wt"),
        branch: format!("agent/{short}"),
    })
}

/// worktree 创建（幂等：目录已是 worktree 直接复用）。pub(crate)——S6 起会话级
/// worktree 由 hub（调度循环）派发前调用，与任务 worktree 同一实现同一口径。
pub(crate) fn ensure_worktree(repo: &Path, work_dir: &Path, branch: &str) -> Result<(), HarnessError> {
    // 同 task_id 重发（重试残留）：worktree 已建好则复用，保证幂等
    if work_dir.join(".git").exists() {
        return Ok(());
    }
    let add = |extra: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .arg("worktree")
            .arg("add")
            .arg(work_dir)
            .args(extra)
            .output()
            .map_err(|e| HarnessError::retryable(format!("git worktree add 启动失败: {e}")))
    };
    // 首选建新分支；分支已存在（异常残留）则落到已有分支再试
    let first = add(&["-b", branch])?;
    if first.status.success() || work_dir.join(".git").exists() {
        return Ok(());
    }
    let second = add(&[branch])?;
    if second.status.success() || work_dir.join(".git").exists() {
        return Ok(());
    }
    Err(HarnessError::retryable(format!(
        "git worktree add 失败: {}; {}",
        String::from_utf8_lossy(&first.stderr).trim(),
        String::from_utf8_lossy(&second.stderr).trim(),
    )))
}

/// 字节切点回退到 UTF-8 字符边界（评审 低#8）：截断起点恰好劈开多字节字符时，
/// 回退避免边界处必现的 U+FFFD。源是进程 stdout 任意字节，中段非法字节仍由
/// 调用方的 from_utf8_lossy 吸收（那不是截断引入的）。
fn floor_char_boundary(data: &[u8], mut i: usize) -> usize {
    // UTF-8 续字节形态 0b10xx_xxxx；越过它们即落在字符起点
    while i < data.len() && (data[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    i
}

/// 读取文件尾部（lossy，整体非 UTF-8 由 replacement 字符吸收；起点经边界回退）。
fn tail_bytes(path: &Path, max: usize) -> String {
    let Ok(data) = std::fs::read(path) else { return String::new() };
    let start = floor_char_boundary(&data, data.len().saturating_sub(max));
    String::from_utf8_lossy(&data[start..]).into_owned()
}

/// stdout 尾部截断：超过 64KB 只保留尾部，并附截断标记（含原始字节数；起点经边界回退）。
fn truncate_tail(data: &[u8], max: usize) -> String {
    if data.len() <= max {
        return String::from_utf8_lossy(data).into_owned();
    }
    let start = floor_char_boundary(data, data.len() - max);
    format!(
        "... [截断：原始 {} 字节，仅保留尾部 64KB] ...\n{}",
        data.len(),
        String::from_utf8_lossy(&data[start..])
    )
}

/// 历史回放渲染（§11.1 拍板：CLI 首期唯一实现 = 全量消息逐条角色标注 +
/// 首部【工作约定】段，与 dispatch 快照模板同风格——实现偏差 #5）。
/// 空正文的不回放出（占位/失败无产出的 assistant 行，无可回放内容）。
/// V5 S7：附【会话来源】段（hub 注入会话来源标注）——agent 知道自己所属会话，
/// 经工作台 MCP create_todo 建出的待办会自动回填 todos.session_id（env 机制在
/// 子进程侧，见 mcp::SESSION_ENV_VAR）。
pub(crate) fn render_chat_prompt(session_id: &str, messages: &[ChatMessage]) -> String {
    let mut p = String::from(
        "【工作约定】\n\
         · 不改动与对话无关的文件\n\
         · 结合全部历史继续这轮对话，本轮回复输出到 stdout（纯文本；引用资料用「标题 + URL」，不落地文件）\n\
         · 不要提交 chat.md 本身\n",
    );
    p.push_str(&format!(
        "\n【会话来源】\n\
         · 本对话属于工作台会话 {session_id}；你经工作台 MCP create_todo 建出的待办会自动标注来源会话\n\
         · 待办不会自动执行——指派与派发由用户在 GUI 完成\n",
    ));
    for m in messages {
        let label = match m.role.as_str() {
            "user" => "用户",
            "assistant" => "助手",
            "system" => "系统",
            other => other, // 未知角色原样标注（防注入面不猜语义）
        };
        p.push_str(&format!("\n## {label}\n{}\n", m.content));
    }
    p
}

/// chat 子进程的取消清理守卫：hub 判超时/取消会 drop chat future（trait 内不轮询），
/// Drop 时子进程可能仍在跑——best-effort 杀进程树（与 dispatch 的 hub 触发 kill 同口径）。
struct KillOnDrop {
    pid: u32,
    done: bool,
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if !self.done {
            let _ = kill_pid_tree(self.pid);
        }
    }
}

fn git_diff_stat(work_dir: &Path) -> Result<String, HarnessError> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(work_dir)
        .args(["diff", "--stat"])
        .output()
        .map_err(|e| HarnessError::permanent(format!("git diff --stat 启动失败: {e}")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(HarnessError::permanent(format!(
            "git diff --stat 退出码 {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// 拉起 CLI 子进程。白名单裸名直传 spawn 失败后若错误为 NotFound（Windows npm 安装形态
/// 只有 .cmd shim，CreateProcess 按 PATH 只补 .exe、不解析 .cmd）→ 回落
/// `cmd /c <name> ...args` 再试一次（cmd 按 PATHEXT 解析 .cmd）；绝对路径与其他错误不回落。
/// stdio 文件句柄由调用方持有，每次尝试 try_clone（offset 共享无碍：实际写文件的只有一个进程）。
/// session_id（V5 S7）：Some → 注入 `WORKBENCH_SESSION_ID` 供子进程拉起的 --mcp 进程
/// 回填 todos.session_id；None → 显式清除（防外层环境残留把任务误标进别人会话）。
/// 返回 (child, 是否走了 cmd 兜底)；Err 为错误细节（不含 command 名，由调用方拼）。
async fn spawn_with_fallback(
    command: &str,
    args: &[String],
    work_dir: &Path,
    stdout_f: &std::fs::File,
    stderr_f: &std::fs::File,
    bare_name: bool,
    session_id: Option<&str>,
) -> Result<(Child, bool), String> {
    let attempt = |program: &str, argv: &[String]| -> std::io::Result<Child> {
        let mut cmd = tokio::process::Command::new(program);
        #[cfg(unix)]
        cmd.process_group(0);
        cmd.args(argv)
            .current_dir(work_dir)
            .stdout(std::process::Stdio::from(stdout_f.try_clone()?))
            .stderr(std::process::Stdio::from(stderr_f.try_clone()?));
        match session_id {
            Some(sid) => {
                cmd.env(crate::mcp::SESSION_ENV_VAR, sid);
            }
            None => {
                cmd.env_remove(crate::mcp::SESSION_ENV_VAR);
            }
        }
        cmd.spawn()
    };
    match attempt(command, args) {
        Ok(child) => Ok((child, false)),
        Err(e) if !(cfg!(windows) && bare_name && e.kind() == std::io::ErrorKind::NotFound) => Err(e.to_string()),
        Err(first_err) => {
            let mut cmd_args = Vec::with_capacity(args.len() + 2);
            cmd_args.push("/c".to_string());
            cmd_args.push(command.to_string());
            cmd_args.extend(args.iter().cloned());
            match attempt("cmd", &cmd_args) {
                Ok(child) => Ok((child, true)),
                Err(second_err) => Err(format!(
                    "直启 {first_err}；回落 cmd /c 仍失败: {second_err}"
                )),
            }
        }
    }
}

/// 杀进程树：Windows 用 taskkill /T /F（含孙进程）；128 = 进程已不存在，视为成功。
#[cfg(windows)]
fn kill_pid_tree(pid: u32) -> Result<(), HarnessError> {
    let out = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output()
        .map_err(|e| HarnessError::retryable(format!("taskkill 启动失败: {e}")))?;
    if out.status.success() || out.status.code() == Some(128) {
        Ok(())
    } else {
        Err(HarnessError::retryable(format!(
            "taskkill 退出码 {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

#[cfg(not(windows))]
fn kill_pid_tree(pid: u32) -> Result<(), HarnessError> {
    // 仅终止启动时创建的独立进程组，不能向调用进程所在的组发信号。
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let group = i32::try_from(pid).ok().filter(|&n| n > 1)
        .ok_or_else(|| HarnessError::config("进程组编号无效"))?;
    // SAFETY: Linux kill 接受负进程组编号，9 为 SIGKILL，ESRCH 表示已经退出。
    if unsafe { kill(-group, 9) } == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(3) { Ok(()) } else { Err(HarnessError::retryable(err.to_string())) }
}

/// 进程表：procs = 派发后未收割的子进程句柄（TaskHandle 的内存侧镜像）；
/// killed = 已被 hub 超时/取消杀掉的 PID（poll 据它给出精确终态说明，句柄即删不留泄漏）。
#[derive(Default)]
struct CliProcs {
    procs: std::collections::HashMap<u32, Child>,
    killed: std::collections::HashSet<u32>,
    /// dispatch 信息出口（调度循环按任务注入；None = 直接构造的适配器，提示丢弃）
    run_log_sink: Option<std::sync::Arc<dyn Fn(&str) + Send + Sync>>,
}

pub struct CliAdapter {
    state: Mutex<CliProcs>,
}

impl CliAdapter {
    pub fn new() -> Self {
        CliAdapter { state: Mutex::new(CliProcs::default()) }
    }

    fn lock(&self) -> MutexGuard<'_, CliProcs> {
        self.state.lock().unwrap()
    }

    /// 记录一行 dispatch 提示（run_log 的内存侧出口）；无 sink 时静默丢弃（单测直接构造场景）。
    fn log_sink_line(&self, line: &str) {
        if let Some(sink) = self.lock().run_log_sink.clone() {
            sink(line);
        }
    }
}

impl Default for CliAdapter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl AgentAdapter for CliAdapter {
    fn kind(&self) -> &'static str {
        "cli"
    }

    fn set_run_log_sink(&self, sink: std::sync::Arc<dyn Fn(&str) + Send + Sync>) {
        self.lock().run_log_sink = Some(sink);
    }

    async fn card(&self, cfg: &AdapterConfig) -> Result<AgentCard, HarnessError> {
        let c = CliConfig::parse(cfg)?;
        Ok(AgentCard {
            name: c.command.clone(),
            description: format!("本地 CLI agent（{} 子进程派发，prompt 经任务文件传入）", c.command),
            capabilities: vec!["text-in".into(), "text-out".into()],
            url: None,
        })
    }

    async fn dispatch(
        &self,
        cfg: &AdapterConfig,
        task: &TaskEnvelope,
    ) -> Result<TaskHandle, HarnessError> {
        let c = CliConfig::parse(cfg)?;
        validate_command(&c.command)?;
        let repo = c.require_repo()?;
        if !repo.exists() {
            return Err(HarnessError::config(format!("repo_path 不存在: {}", repo.display())));
        }
        let task_dir = CliConfig::runs_base(repo).join(&task.task_id);
        std::fs::create_dir_all(&task_dir)
            .map_err(|e| HarnessError::retryable(format!("创建任务目录失败: {e}")))?;
        // worktree 隔离：cwd = 独立 worktree；否则 cwd = repo_path。
        // S6 会话沿用：hub 下发会话 worktree（agent_tasks.session_id 非空）时
        // 不再另建任务 worktree，cwd 直落会话目录（diff 在会话 worktree 累积）。
        // C8：会话 worktree 被人工清理（目录/.git 不在）时按 plan 重建——chat 路径的
        // 存在性回落直接退 repo_path，派发侧退到那里会把任务写进用户主仓；重建失败才回落。
        let (work_dir, branch) = if let Some(d) = &task.work_dir {
            let dir = PathBuf::from(d);
            if dir.join(".git").exists() {
                (dir, task.work_dir_branch.clone())
            } else if let Some(b) = task.work_dir_branch.clone() {
                match ensure_worktree(repo, &dir, &b) {
                    Ok(()) => (dir, Some(b)),
                    Err(e) => {
                        self.log_sink_line(&format!(
                            "会话 worktree 重建失败（回落 repo_path，本任务不再隔离）: {}",
                            e.msg
                        ));
                        (repo.to_path_buf(), None)
                    }
                }
            } else {
                (repo.to_path_buf(), None)
            }
        } else if c.worktree {
            let work_dir = task_dir.join("wt");
            let branch = branch_name(&task.task_id);
            ensure_worktree(repo, &work_dir, &branch)?;
            (work_dir, Some(branch))
        } else {
            (repo.to_path_buf(), None)
        };
        // prompt 走任务文件，命令行只传短指令。落盘位置（评审 中#2）：worktree 隔离时
        // 随 cwd（worktree 是一次性分支，task.md 在其中无碍）；直跑主仓时落仓外任务目录
        // task_dir（{repo}-runs\<task_id>\，与 stdout/stderr 同处）——主仓根不再反复出现
        // 临时文件，且按 task_id 隔离，并发任务无互相覆盖窗口
        let task_md = if work_dir != repo {
            work_dir.join("task.md")
        } else {
            task_dir.join("task.md")
        };
        std::fs::write(&task_md, &task.prompt)
            .map_err(|e| HarnessError::retryable(format!("写 task.md 失败: {e}")))?;
        let instruction = format!(
            "阅读并执行任务文件 {} 中的指令，完成后把结果摘要输出到 stdout；不要提交 task.md 本身",
            task_md.display()
        );
        let args: Vec<String> = c
            .args_template
            .iter()
            .map(|a| a.replace("{{prompt_ref}}", &instruction).replace("{{task_id}}", &task.task_id))
            .collect();
        let stdout_path = task_dir.join("stdout.txt");
        let stderr_path = task_dir.join("stderr.txt");
        let stdout_f = std::fs::File::create(&stdout_path)
            .map_err(|e| HarnessError::retryable(format!("创建 stdout 文件失败: {e}")))?;
        let stderr_f = std::fs::File::create(&stderr_path)
            .map_err(|e| HarnessError::retryable(format!("创建 stderr 文件失败: {e}")))?;
        // 白名单裸名直启 NotFound（npm 安装形态无 .exe）→ 回落 cmd /c；spawn 失败（找不到
        // 可执行文件等）重跑同样失败 → 不可重试
        let (child, used_cmd_fallback) =
            spawn_with_fallback(&c.command, &args, &work_dir, &stdout_f, &stderr_f, is_bare_command(&c.command), task.session_id.as_deref())
                .await
                .map_err(|detail| HarnessError::config(format!("spawn {} 失败: {detail}", c.command)))?;
        if used_cmd_fallback {
            self.log_sink_line("bare name 直启失败（无 .exe），回落 cmd /c 重试");
        }
        let pid = child
            .id()
            .ok_or_else(|| HarnessError::config("spawn 成功但取不到 PID"))?;
        self.lock().procs.insert(pid, child);
        let handle = CliHandle {
            pid,
            work_dir: work_dir.display().to_string(),
            branch,
            stdout_path: stdout_path.display().to_string(),
            stderr_path: stderr_path.display().to_string(),
            // 结果头部 branch/worktree 行口径 = cwd 真的落在独立 worktree（C8 回落后
            // 不虚报 worktree）；会话 worktree 复用（S6）同此口径
            worktree: work_dir != repo,
        };
        let json = serde_json::to_string(&handle)
            .map_err(|e| HarnessError::permanent(format!("编码 TaskHandle 失败: {e}")))?;
        Ok(TaskHandle(json))
    }

    async fn poll(
        &self,
        _cfg: &AdapterConfig,
        handle: &TaskHandle,
    ) -> Result<RunState, HarnessError> {
        let h = CliHandle::parse(handle)?;
        let exited: Option<Option<i32>> = {
            let mut st = self.lock();
            if st.killed.contains(&h.pid) {
                return Ok(RunState::Failed("进程已被 kill（hub 超时/取消）".into()));
            }
            match st.procs.get_mut(&h.pid) {
                Some(child) => match child.try_wait() {
                    Ok(None) => None,
                    Ok(Some(status)) => {
                        st.procs.remove(&h.pid);
                        Some(status.code())
                    }
                    Err(e) => {
                        st.procs.remove(&h.pid);
                        return Err(HarnessError::retryable(format!("try_wait 失败: {e}")));
                    }
                },
                // 句柄不在内存表：适配器重启或已被回收，无法再判定 → 按失败上报让 hub 收敛
                None => return Ok(RunState::Failed("进程句柄不在内存表中（适配器重启或已回收）".into())),
            }
        };
        match exited {
            None => Ok(RunState::Running),
            Some(Some(0)) => Ok(RunState::Done),
            Some(code) => {
                let mut msg = format!(
                    "进程退出码 {}",
                    code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into())
                );
                let tail = tail_bytes(Path::new(&h.stderr_path), STDERR_TAIL_BYTES);
                if !tail.trim().is_empty() {
                    msg.push_str(&format!("；stderr 尾部: {}", tail.trim_end().chars().take(500).collect::<String>()));
                }
                Ok(RunState::Failed(msg))
            }
        }
    }

    async fn fetch_result(
        &self,
        _cfg: &AdapterConfig,
        handle: &TaskHandle,
    ) -> Result<String, HarnessError> {
        let h = CliHandle::parse(handle)?;
        // 防御：poll=Done 路径已回收子进程；仍在表中说明状态错位（fetch 只服务 Done 路径）
        if self.lock().procs.contains_key(&h.pid) {
            return Err(HarnessError::permanent("任务仍在运行，不能收取结果"));
        }
        let stdout_raw = std::fs::read(&h.stdout_path)
            .map_err(|e| HarnessError::permanent(format!("读取 stdout 失败: {e}")))?;
        let mut out = String::new();
        if h.worktree {
            out.push_str(&format!("branch: {}\n", h.branch.as_deref().unwrap_or("?")));
            out.push_str(&format!("worktree: {}\n", h.work_dir));
            out.push_str("--- stdout ---\n");
        }
        out.push_str(&truncate_tail(&stdout_raw, MAX_RESULT_BYTES));
        if h.worktree {
            out.push_str("\n--- git diff --stat ---\n");
            match git_diff_stat(Path::new(&h.work_dir)) {
                Ok(stat) => out.push_str(&stat),
                Err(e) => out.push_str(&format!("[git diff --stat 失败: {0}]", e.msg)),
            }
        }
        Ok(out)
    }

    async fn kill(&self, handle: &TaskHandle) -> Result<(), HarnessError> {
        let h = CliHandle::parse(handle)?;
        #[cfg(windows)]
        kill_pid_tree(h.pid)?;
        // 句柄先出表再收割：MutexGuard 不得跨 await 持有
        let mut child = {
            let mut st = self.lock();
            #[cfg(unix)]
            if st.procs.contains_key(&h.pid) {
                kill_pid_tree(h.pid)?;
            }
            let child = st.procs.remove(&h.pid);
            st.killed.insert(h.pid);
            child
        };
        if let Some(child) = child.as_mut() {
            #[cfg(not(windows))]
            {
                let _ = child.kill().await;
            }
            let _ = child.wait().await; // 进程已被 taskkill 杀死，立即返回
        }
        Ok(())
    }

    /// 会话通道 = 历史回放（§11.1）：全量消息渲染进 chat.md（临时文件，复用 dispatch 的
    /// 文件 + 命令白名单 + cmd /c 兜底机制）→ 子进程一次性执行 → stdout 原文收回复。
    /// 单发同步：trait 内不轮询不判超时——hub 用 tokio::time::timeout 包裹本 future，
    /// 判超时即 drop，KillOnDrop 杀进程树。64KB 截断在 hub 写入点执行，本函数返回原文。
    /// 会话级 worktree（S6）：hub 首轮派发懒创建并回填 sessions（cfg worktree=true
    /// 口径）；本适配器按同一路径（plan_session_worktree）推导——目录已建成（.git 在）
    /// 则 cwd 落入会话 worktree（多轮 diff 同一 worktree 累积），否则回落 repo_path
    /// （无 worktree 配置 / 残留被人工清理，同任务「未开 worktree」口径）。
    async fn chat(
        &self,
        cfg: &AdapterConfig,
        envelope: &ChatEnvelope,
    ) -> Result<ChatReply, HarnessError> {
        let c = CliConfig::parse(cfg)?;
        validate_command(&c.command)?;
        let repo = c.require_repo()?;
        if !repo.exists() {
            return Err(HarnessError::config(format!("repo_path 不存在: {}", repo.display())));
        }
        let cwd = if c.worktree {
            let wt = plan_session_worktree(cfg, &envelope.session_id)?.dir;
            if wt.join(".git").exists() { wt } else { repo.to_path_buf() }
        } else {
            repo.to_path_buf()
        };
        let chat_dir = CliConfig::runs_base(repo).join(format!("chat-{}", envelope.session_id));
        std::fs::create_dir_all(&chat_dir)
            .map_err(|e| HarnessError::retryable(format!("创建会话运行目录失败: {e}")))?;
        // prompt 走会话文件：完整历史落盘，命令行只传短指令
        let chat_md = chat_dir.join("chat.md");
        std::fs::write(&chat_md, render_chat_prompt(&envelope.session_id, &envelope.messages))
            .map_err(|e| HarnessError::retryable(format!("写 chat.md 失败: {e}")))?;
        let instruction = format!(
            "阅读对话文件 {}，结合全部历史继续这轮对话，只把本轮回复输出到 stdout；不要提交 chat.md 本身",
            chat_md.display()
        );
        let args: Vec<String> = c
            .args_template
            .iter()
            .map(|a| a.replace("{{prompt_ref}}", &instruction).replace("{{task_id}}", &envelope.session_id))
            .collect();
        let stdout_path = chat_dir.join("stdout.txt");
        let stderr_path = chat_dir.join("stderr.txt");
        let stdout_f = std::fs::File::create(&stdout_path)
            .map_err(|e| HarnessError::retryable(format!("创建 stdout 文件失败: {e}")))?;
        let stderr_f = std::fs::File::create(&stderr_path)
            .map_err(|e| HarnessError::retryable(format!("创建 stderr 文件失败: {e}")))?;
        let (mut child, used_cmd_fallback) =
            spawn_with_fallback(&c.command, &args, &cwd, &stdout_f, &stderr_f, is_bare_command(&c.command), Some(&envelope.session_id))
                .await
                .map_err(|detail| HarnessError::config(format!("spawn {} 失败: {detail}", c.command)))?;
        if used_cmd_fallback {
            self.log_sink_line("bare name 直启失败（无 .exe），回落 cmd /c 重试");
        }
        let pid = child
            .id()
            .ok_or_else(|| HarnessError::config("spawn 成功但取不到 PID"))?;
        let mut guard = KillOnDrop { pid, done: false };
        // 单发等待：无 poll 循环；future 被 hub drop（超时/取消）时 guard 杀进程树
        let status = child.wait().await.map_err(|e| {
            guard.done = true; // wait 自身失败：句柄已不可用，不再重复杀
            HarnessError::retryable(format!("等待子进程失败: {e}"))
        })?;
        guard.done = true;
        if !status.success() {
            let mut msg = format!(
                "进程退出码 {}",
                status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into())
            );
            let tail = tail_bytes(&stderr_path, STDERR_TAIL_BYTES);
            if !tail.trim().is_empty() {
                msg.push_str(&format!("；stderr 尾部: {}", tail.trim_end().chars().take(500).collect::<String>()));
            }
            // 非零退出多为瞬时崩溃/限流，按可重试上报（与任务通道 poll=Failed 同口径）
            return Err(HarnessError::retryable(msg));
        }
        let text = String::from_utf8_lossy(
            &std::fs::read(&stdout_path)
                .map_err(|e| HarnessError::permanent(format!("读取 stdout 失败: {e}")))?,
        )
        .into_owned();
        Ok(ChatReply { text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 假 CLI 配置：node -e <script>（node 在白名单内，跨平台可用）。
    fn node_cfg(repo: &Path, script: &str, extra: &[(&str, serde_json::Value)]) -> AdapterConfig {
        let mut cfg = serde_json::json!({
            "command": "node",
            "args_template": ["-e", script],
            "worktree": false,
            "repo_path": repo.display().to_string(),
            "timeout_secs": 1800,
            "poll_interval_secs": 5,
            "max_attempts": 2,
        });
        for (k, v) in extra {
            cfg[k] = v.clone();
        }
        cfg
    }

    fn envelope(task_id: &str, prompt: &str) -> TaskEnvelope {
        TaskEnvelope { task_id: task_id.into(), prompt: prompt.into(), timeout_secs: 1800, ..Default::default() }
    }

    /// poll 直到终态（有界等待，间隔 50ms）。
    async fn wait_terminal(
        adapter: &CliAdapter,
        handle: &TaskHandle,
    ) -> RunState {
        for _ in 0..200 {
            match adapter.poll(&serde_json::json!({}), handle).await.unwrap() {
                RunState::Running => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                state => return state,
            }
        }
        panic!("假 CLI 未在 10s 内到达终态");
    }

    #[test]
    fn command_whitelist_validation() {
        assert!(validate_command("kimi").is_ok());
        assert!(validate_command("node").is_ok());
        assert!(validate_command("fakecli").is_ok()); // 测试钩子白名单（仅单测可见）
        assert_eq!(validate_command(r"C:\Tools\kimi.exe").is_ok(), cfg!(windows));
        assert!(validate_command("/usr/bin/node").is_ok());
        assert!(validate_command("/usr/local/bin/kimi").is_ok());
        assert!(validate_command("").is_err());
        assert!(validate_command("cmd").is_err()); // §9 明示的防任意执行面
        assert!(validate_command("evil.exe").is_err());
        assert!(validate_command("some tool").is_err()); // 含空格的串拒绝
        assert!(validate_command("..\\..\\Windows\\System32\\calc.exe").is_err()); // 相对路径拒绝
    }

    /// config 缺 worktree 字段 → 缺省隔离（安全默认）；
    /// 只有显式 worktree=false 才直跑主仓。
    #[test]
    fn worktree_defaults_to_true_when_missing() {
        let cfg = serde_json::json!({"command": "node"});
        assert!(CliConfig::parse(&cfg).unwrap().worktree, "缺省 worktree 应为 true");
        let cfg = serde_json::json!({"command": "node", "worktree": false});
        assert!(!CliConfig::parse(&cfg).unwrap().worktree, "显式 false 才关闭隔离");
        let cfg = serde_json::json!({"command": "node", "worktree": true});
        assert!(CliConfig::parse(&cfg).unwrap().worktree);
    }

    #[tokio::test]
    async fn card_is_static_from_config() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('x')", &[]);
        let card = adapter.card(&cfg).await.unwrap();
        assert_eq!(card.name, "node");
        assert!(!card.capabilities.is_empty());
    }

    #[tokio::test]
    async fn dispatch_poll_fetch_success() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('FAKE-RESULT-OK')", &[]);
        let task = envelope("11111111-2222-3333-4444-555555555555", "完整任务指令文本");
        let handle = adapter.dispatch(&cfg, &task).await.unwrap();
        let h = CliHandle::parse(&handle).unwrap();
        assert!(h.pid > 0);
        // 评审 中#2：未开 worktree → cwd = repo_path，但 task.md 落仓外任务目录
        // （{repo}-runs\<task_id>\），主仓根不得出现 task.md
        let task_md = tmp
            .path()
            .join(format!("{}-runs", tmp.path().display()))
            .join("11111111-2222-3333-4444-555555555555")
            .join("task.md");
        assert_eq!(std::fs::read_to_string(&task_md).unwrap(), "完整任务指令文本");
        assert!(!tmp.path().join("task.md").exists(), "主仓根不得落 task.md");
        assert_eq!(h.work_dir, tmp.path().display().to_string());
        // 全链路：Running → Done → fetch_result
        assert_eq!(adapter.poll(&cfg, &handle).await.unwrap(), RunState::Running);
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("FAKE-RESULT-OK"), "result: {result}");
        // 收取后可重复读取（hub 落库前的展示路径）
        assert!(adapter.fetch_result(&cfg, &handle).await.unwrap().contains("FAKE-RESULT-OK"));
    }

    #[tokio::test]
    async fn non_zero_exit_reports_code_and_stderr_tail() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.error('BOOM-STDERR'); process.exit(3)", &[]);
        let handle = adapter.dispatch(&cfg, &envelope("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "p")).await.unwrap();
        match wait_terminal(&adapter, &handle).await {
            RunState::Failed(msg) => {
                assert!(msg.contains('3'), "msg: {msg}");
                assert!(msg.contains("BOOM-STDERR"), "msg: {msg}");
            }
            other => panic!("期望 Failed，得到 {other:?}"),
        }
    }

    #[tokio::test]
    async fn kill_process_tree_on_hub_timeout() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "setTimeout(function(){}, 60000)", &[]);
        let handle = adapter.dispatch(&cfg, &envelope("99999999-8888-7777-6666-555555555555", "p")).await.unwrap();
        // hub 视角：started_at + timeout 超时 → 调 kill（本测试模拟，timeout_secs 由 hub 判）
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(adapter.poll(&cfg, &handle).await.unwrap(), RunState::Running);
        adapter.kill(&handle).await.unwrap();
        match wait_terminal(&adapter, &handle).await {
            RunState::Failed(msg) => assert!(msg.contains("已被 kill"), "msg: {msg}"),
            other => panic!("期望 Failed，得到 {other:?}"),
        }
        // 幂等：再杀不报错（进程已不存在）
        adapter.kill(&handle).await.unwrap();
    }

    #[tokio::test]
    async fn fetch_result_truncates_large_stdout() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('x'.repeat(100000))", &[]);
        let handle = adapter.dispatch(&cfg, &envelope("cccccccc-dddd-eeee-ffff-000000000000", "p")).await.unwrap();
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("截断"), "应有截断标记");
        // 'x'*100000 + '\n' = 100001 字节
        assert!(result.contains("原始 100001 字节"), "标记应含原始字节数");
        assert!(result.len() < MAX_RESULT_BYTES + 200);
        assert!(result.trim_end().ends_with('x'));
    }

    #[tokio::test]
    async fn prompt_ref_template_replaced_with_short_instruction() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        // argv[1] 应为短指令（node -e 下 process.argv[1] 起为附加参数）
        let cfg = node_cfg(
            tmp.path(),
            "console.log('ARGV=' + process.argv[1])",
            &[("args_template", serde_json::json!(["-e", "console.log('ARGV=' + process.argv[1])", "{{prompt_ref}}"]))],
        );
        let handle = adapter.dispatch(&cfg, &envelope("dddddddd-eeee-ffff-0000-111111111111", "完整 prompt 文本")).await.unwrap();
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("ARGV=阅读并执行任务文件"), "result: {result}");
        assert!(result.contains("task.md"), "result: {result}");
        assert!(!result.contains("完整 prompt 文本"), "命令行不得出现完整 prompt");
        assert!(!result.contains("{{prompt_ref}}"), "模板变量应被替换");
    }

    #[tokio::test]
    async fn worktree_mode_full_flow() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
        let cfg = node_cfg(
            &repo,
            "require('fs').appendFileSync('base.txt','WT-CHANGE\\n'); console.log('WT-DONE')",
            &[("worktree", serde_json::Value::Bool(true))],
        );
        let task_id = "abcdef12-3456-7890-abcd-ef1234567890";
        let handle = adapter.dispatch(&cfg, &envelope(task_id, "在 worktree 里干活")).await.unwrap();
        let h = CliHandle::parse(&handle).unwrap();
        // worktree 落在 repo 外：{repo}-runs\{task_id}\wt，分支 agent/abcdef12
        assert!(Path::new(&h.work_dir).ends_with("wt"), "work_dir: {}", h.work_dir);
        assert!(h.work_dir.contains("-runs"), "work_dir: {}", h.work_dir);
        assert_eq!(h.branch.as_deref(), Some("agent/abcdef12"));
        assert!(Path::new(&h.work_dir).join("task.md").exists());
        assert_eq!(std::fs::read_to_string(Path::new(&h.work_dir).join("task.md")).unwrap(), "在 worktree 里干活");
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("branch: agent/abcdef12"), "result: {result}");
        assert!(result.contains("worktree:"), "result: {result}");
        assert!(result.contains("WT-DONE"), "result: {result}");
        assert!(result.contains("git diff --stat"), "result: {result}");
        assert!(result.contains("base.txt"), "result: {result}");
        // worktree 确实被 git 管理（diff --stat 以 worktree 为 cwd 生效）
        git(&["worktree", "remove", "--force", &h.work_dir]);
    }

    #[tokio::test]
    async fn dispatch_rejects_bad_config() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        // 非白名单命令 → Config 错误（不可重试）
        let cfg = node_cfg(tmp.path(), "console.log('x')", &[("command", serde_json::json!("evil.exe"))]);
        let err = adapter.dispatch(&cfg, &envelope("eeeeeeee-ffff-0000-1111-222222222222", "p")).await.unwrap_err();
        assert!(!err.retryable, "配置错误不可重试: {err}");
        assert!(err.msg.contains("白名单"), "{err}");
        // repo_path 不存在 → Config 错误
        let mut bad_repo = node_cfg(tmp.path(), "console.log('x')", &[]);
        bad_repo["repo_path"] = serde_json::json!(tmp.path().join("no-such").display().to_string());
        let err = adapter.dispatch(&bad_repo, &envelope("eeeeeeee-ffff-0000-1111-222222222223", "p")).await.unwrap_err();
        assert!(!err.retryable && err.msg.contains("repo_path"), "{err}");
    }

    /// 评审 高#1：repo_path 不再兜机器特定默认——config 缺省（且 hub 未注入到）时
    /// 报清晰 config 错误并指向 agent.default_repo，不再静默写向硬编码路径。
    #[tokio::test]
    async fn missing_repo_path_is_clear_config_error() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let mut cfg = node_cfg(tmp.path(), "console.log('x')", &[]);
        cfg.as_object_mut().unwrap().remove("repo_path");
        let err = adapter.dispatch(&cfg, &envelope("eeeeeeee-0000-1111-2222-333333333333", "p")).await.unwrap_err();
        assert!(!err.retryable, "{err}");
        assert!(err.msg.contains("agent.default_repo"), "{err}");
        // 空串同缺省
        cfg["repo_path"] = serde_json::json!("  ");
        let err = adapter.dispatch(&cfg, &envelope("eeeeeeee-0000-1111-2222-333333333334", "p")).await.unwrap_err();
        assert!(err.msg.contains("agent.default_repo"), "{err}");
        // chat 同口径
        let err = adapter
            .chat(&cfg, &ChatEnvelope { session_id: "s-norepo".into(), messages: vec![], timeout_secs: 60 })
            .await
            .unwrap_err();
        assert!(!err.retryable && err.msg.contains("agent.default_repo"), "{err}");
    }

    /// exe 探测冒烟：cargo test 恒在 target/ 下运行，祖先链必有本仓 .git
    #[test]
    fn probe_repo_from_exe_finds_workspace() {
        let p = probe_repo_from_exe().expect("测试二进制在 target/ 下，应探到本仓 .git");
        assert!(p.join(".git").exists());
    }

    /// 手写夹具确认 truncate_tail 的边界：小内容原样、大内容留尾+标记。
    #[test]
    fn truncate_tail_edges() {
        let small = "abc".repeat(10);
        assert_eq!(truncate_tail(small.as_bytes(), MAX_RESULT_BYTES), small);
        let big = "y".repeat(MAX_RESULT_BYTES + 5);
        let out = truncate_tail(big.as_bytes(), MAX_RESULT_BYTES);
        assert!(out.contains("截断"));
        assert!(out.ends_with("yyyyy"));
        assert!(out.len() > MAX_RESULT_BYTES && out.len() < MAX_RESULT_BYTES + 120);
    }

    /// 低#8：truncate_tail / tail_bytes 起点回退到 UTF-8 字符边界——
    /// 切点劈开多字节字符时不再在头部产生 U+FFFD（整体非 UTF-8 的中段仍 lossy）。
    #[test]
    fn truncate_tail_backs_off_to_char_boundary() {
        // x*(MAX-1) + 中(3B) + y*(MAX-2) → 切点 = MAX = 「中」的第二字节
        let mut data = "x".repeat(MAX_RESULT_BYTES - 1).into_bytes();
        data.extend_from_slice("中".as_bytes());
        data.extend_from_slice("y".repeat(MAX_RESULT_BYTES - 2).as_bytes());
        let out = truncate_tail(&data, MAX_RESULT_BYTES);
        assert!(out.contains("截断"));
        assert!(!out.contains('\u{FFFD}'), "边界回退后头部不得出现替换字符");
        let tail = out.rsplit('\n').next().unwrap();
        assert_eq!(tail.len(), MAX_RESULT_BYTES - 2, "中字整体让位，尾部纯 y");
        // floor_char_boundary 单测口径：续字节（0b10xx_xxxx）被越过，起点字与边界不动
        let buf = "a中b".as_bytes();
        assert_eq!(floor_char_boundary(buf, 0), 0);
        assert_eq!(floor_char_boundary(buf, 1), 1); // 「中」首字节是边界
        assert_eq!(floor_char_boundary(buf, 2), 4); // 续字节 → 越过整个「中」
        assert_eq!(floor_char_boundary(buf, 3), 4);
        assert_eq!(floor_char_boundary(buf, 4), 4);
    }

    /// 假 .cmd shim 落盘：cmd /c 解析当前目录优先于 PATH（cwd = 派发目录即可命中）；
    /// CRLF 是 cmd 批处理的稳妥行尾（纯 LF 的 label/goto 场景有解析坑）。
    #[cfg(windows)]
    fn write_fake_cmd(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, body).unwrap();
        p
    }

    /// 白名单裸名直启 NotFound（npm 安装形态无 .exe）→ 自动回落 cmd /c 成功；
    /// 兜底提示经 run_log sink 留一行。
    #[cfg(windows)]
    #[tokio::test]
    async fn bare_whitelist_name_falls_back_to_cmd_success() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        write_fake_cmd(tmp.path(), "fakecli", "@echo FAKE-CMD-OK\r\n");
        // fakecli 经测试钩子入白名单；机器上无 fakecli.exe → 直启必 NotFound
        let cfg = node_cfg(tmp.path(), "console.log('unused')", &[("command", serde_json::json!("fakecli"))]);
        let captured: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::default();
        let cap2 = captured.clone();
        adapter.set_run_log_sink(std::sync::Arc::new(move |line: &str| {
            cap2.lock().unwrap().push(line.to_string());
        }));
        let handle = adapter
            .dispatch(&cfg, &envelope("11111111-2222-3333-4444-555555555555", "p"))
            .await
            .unwrap();
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("FAKE-CMD-OK"), "result: {result}");
        let lines = captured.lock().unwrap();
        assert!(lines.iter().any(|l| l.contains("回落 cmd /c")), "sink lines: {lines:?}");
    }

    /// 兜底路径上的非零退出：poll 报退出码 + stderr 尾部（与直启失败同口径）。
    #[cfg(windows)]
    #[tokio::test]
    async fn cmd_fallback_nonzero_exit_reported() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        write_fake_cmd(tmp.path(), "fakecli", "@echo FAKE-CMD-BAD 1>&2\r\n@exit /b 3\r\n");
        let cfg = node_cfg(tmp.path(), "console.log('unused')", &[("command", serde_json::json!("fakecli"))]);
        let handle = adapter
            .dispatch(&cfg, &envelope("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "p"))
            .await
            .unwrap();
        match wait_terminal(&adapter, &handle).await {
            RunState::Failed(msg) => {
                assert!(msg.contains("退出码 3"), "msg: {msg}");
                assert!(msg.contains("FAKE-CMD-BAD"), "stderr 尾部应入失败说明: {msg}");
            }
            other => panic!("期望 Failed，得到 {other:?}"),
        }
    }

    /// 绝对路径形态不触发兜底：spawn 失败直接报原错误（回落只服务白名单裸名）。
    #[cfg(windows)]
    #[tokio::test]
    async fn absolute_path_spawn_error_has_no_cmd_fallback() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("no-such-tool.exe");
        let cfg = node_cfg(
            tmp.path(),
            "console.log('unused')",
            &[("command", serde_json::json!(missing.display().to_string()))],
        );
        let err = adapter
            .dispatch(&cfg, &envelope("cccccccc-dddd-eeee-ffff-000000000000", "p"))
            .await
            .unwrap_err();
        assert!(!err.retryable, "spawn 配置类错误不可重试: {err}");
        assert!(err.msg.contains("spawn"), "{err}");
        assert!(!err.msg.contains("回落"), "绝对路径不触发 cmd 兜底: {err}");
    }

    /// 兜底也救不了（白名单裸名但机器上无任何可执行形态）：cmd /c 自身能拉起、
    /// 「命令未识别」非零退出（本机实测退出码 1，亦有 9009 形态，与 locale/上下文相关）
    /// → poll 正常报 Failed，stderr 尾部随失败说明上报。
    #[cfg(windows)]
    #[tokio::test]
    async fn cmd_fallback_failure_reports_via_exit_code() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('unused')", &[("command", serde_json::json!("fakecli"))]);
        let handle = adapter
            .dispatch(&cfg, &envelope("dddddddd-eeee-ffff-0000-111111111111", "p"))
            .await
            .unwrap();
        match wait_terminal(&adapter, &handle).await {
            RunState::Failed(msg) => {
                assert!(msg.contains("进程退出码"), "msg: {msg}");
                assert!(!msg.contains("退出码 0"), "未识别命令不应是退出码 0: {msg}");
                assert!(msg.contains("stderr 尾部"), "cmd 的未识别提示应随 stderr 尾部上报: {msg}");
            }
            other => panic!("期望 Failed，得到 {other:?}"),
        }
    }

    // —— 会话通道 chat（V5，§11.1）：历史回放渲染 + 单发执行 ——

    fn chat_msg(role: &str, content: &str) -> ChatMessage {
        ChatMessage { role: role.into(), content: content.into() }
    }

    #[test]
    fn render_chat_prompt_snapshot() {
        // 多轮历史：首部【工作约定】+【会话来源】段 + 逐条角色标注（与 dispatch 快照模板同风格）
        let p = render_chat_prompt(
            "ssssssss-1111-2222-3333-444444444444",
            &[
                chat_msg("user", "第一条"),
                chat_msg("assistant", "回复一"),
                chat_msg("user", "第二条"),
            ],
        );
        assert_eq!(
            p,
            "【工作约定】\n\
             · 不改动与对话无关的文件\n\
             · 结合全部历史继续这轮对话，本轮回复输出到 stdout（纯文本；引用资料用「标题 + URL」，不落地文件）\n\
             · 不要提交 chat.md 本身\n\
             \n\
             【会话来源】\n\
             · 本对话属于工作台会话 ssssssss-1111-2222-3333-444444444444；你经工作台 MCP create_todo 建出的待办会自动标注来源会话\n\
             · 待办不会自动执行——指派与派发由用户在 GUI 完成\n\
             \n\
             ## 用户\n第一条\n\
             \n\
             ## 助手\n回复一\n\
             \n\
             ## 用户\n第二条\n"
        );
        // 空白会话：只有两段首部（会话来源仍标注）
        assert_eq!(
            render_chat_prompt("s-empty", &[]),
            "【工作约定】\n\
             · 不改动与对话无关的文件\n\
             · 结合全部历史继续这轮对话，本轮回复输出到 stdout（纯文本；引用资料用「标题 + URL」，不落地文件）\n\
             · 不要提交 chat.md 本身\n\
             \n\
             【会话来源】\n\
             · 本对话属于工作台会话 s-empty；你经工作台 MCP create_todo 建出的待办会自动标注来源会话\n\
             · 待办不会自动执行——指派与派发由用户在 GUI 完成\n"
        );
        // 单轮 + 空正文 + system 角色标注
        let p = render_chat_prompt(
            "s1",
            &[
                chat_msg("user", "solo"),
                chat_msg("assistant", ""),
                chat_msg("system", "ctx"),
                chat_msg("weird-role", "x"),
            ],
        );
        assert!(p.ends_with("## 用户\nsolo\n\n## 助手\n\n\n## 系统\nctx\n\n## weird-role\nx\n"));
    }

    /// V5 S7：会话来源 env 注入——dispatch/chat 拉起的子进程继承
    /// `WORKBENCH_SESSION_ID`（子进程再拉起的 --mcp 进程据此回填 todos.session_id）；
    /// 会话外任务显式清除该变量（不串源）。
    #[tokio::test]
    async fn session_env_injected_into_child_processes() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('SID=' + (process.env.WORKBENCH_SESSION_ID || 'none'))", &[]);

        // dispatch：带会话来源 → 注入
        let mut task = envelope("77777777-1111-2222-3333-444444444444", "p");
        task.session_id = Some("sess-abc".into());
        let handle = adapter.dispatch(&cfg, &task).await.unwrap();
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let out = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(out.contains("SID=sess-abc"), "out: {out}");

        // dispatch：会话外任务 → 子进程不得见到残留变量
        let handle2 = adapter
            .dispatch(&cfg, &envelope("88888888-1111-2222-3333-444444444444", "p"))
            .await
            .unwrap();
        assert_eq!(wait_terminal(&adapter, &handle2).await, RunState::Done);
        let out2 = adapter.fetch_result(&cfg, &handle2).await.unwrap();
        assert!(out2.contains("SID=none"), "会话外任务不得串源: {out2}");

        // chat：会话轮次恒带来源
        let reply = adapter
            .chat(
                &cfg,
                &ChatEnvelope {
                    session_id: "sess-chat".into(),
                    messages: vec![chat_msg("user", "hi")],
                    timeout_secs: 60,
                },
            )
            .await
            .unwrap();
        assert!(reply.text.contains("SID=sess-chat"), "reply: {:?}", reply.text);
    }

    /// chat 全链路：历史渲染落盘 chat.md → 子进程一次性执行 → stdout 原文收回复。
    #[tokio::test]
    async fn chat_replays_history_and_returns_reply() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('CHAT-REPLY-OK')", &[]);
        let envelope = ChatEnvelope {
            session_id: "ssssssss-1111-2222-3333-444444444444".into(),
            messages: vec![chat_msg("user", "第一条"), chat_msg("assistant", "回复一"), chat_msg("user", "第二条")],
            timeout_secs: 1800,
        };
        let reply = adapter.chat(&cfg, &envelope).await.unwrap();
        assert_eq!(reply.text, "CHAT-REPLY-OK\n");
        // 会话运行目录：{repo}-runs\chat-<session_id>\，chat.md 为渲染快照
        let chat_dir = tmp.path().join(format!("{}-runs", tmp.path().display())).join("chat-ssssssss-1111-2222-3333-444444444444");
        let chat_md = std::fs::read_to_string(chat_dir.join("chat.md")).unwrap();
        assert!(chat_md.starts_with("【工作约定】\n"), "chat.md: {chat_md}");
        assert!(chat_md.contains("【会话来源】"), "会话来源段：{chat_md}");
        assert!(chat_md.contains("本对话属于工作台会话 ssssssss-1111-2222-3333-444444444444"), "chat.md: {chat_md}");
        assert!(chat_md.contains("## 用户\n第一条\n"));
        assert!(chat_md.contains("## 助手\n回复一\n"));
        assert!(chat_md.contains("## 用户\n第二条\n"));
        assert!(chat_dir.join("stdout.txt").exists() && chat_dir.join("stderr.txt").exists());
    }

    /// 空白会话 / 单轮会话边界：无历史也能跑（chat.md 只有工作约定段）。
    #[tokio::test]
    async fn chat_empty_and_single_turn_boundaries() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('OK')", &[]);
        let empty = adapter
            .chat(&cfg, &ChatEnvelope { session_id: "s-empty".into(), messages: vec![], timeout_secs: 60 })
            .await
            .unwrap();
        assert_eq!(empty.text, "OK\n");
        let one = adapter
            .chat(
                &cfg,
                &ChatEnvelope { session_id: "s-one".into(), messages: vec![chat_msg("user", "solo")], timeout_secs: 60 },
            )
            .await
            .unwrap();
        assert_eq!(one.text, "OK\n");
        let chat_md = std::fs::read_to_string(
            tmp.path().join(format!("{}-runs", tmp.path().display())).join("chat-s-empty").join("chat.md"),
        )
        .unwrap();
        assert!(chat_md.starts_with("【工作约定】\n") && !chat_md.contains("## "));
    }

    /// 命令行只带短指令（复用 dispatch 的 {{prompt_ref}} 机制）：完整历史不得出现在 argv。
    #[tokio::test]
    async fn chat_prompt_ref_stays_short_on_cmdline() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(
            tmp.path(),
            "console.log('ARGV=' + process.argv[1])",
            &[("args_template", serde_json::json!(["-e", "console.log('ARGV=' + process.argv[1])", "{{prompt_ref}}"]))],
        );
        let reply = adapter
            .chat(
                &cfg,
                &ChatEnvelope {
                    session_id: "s-argv".into(),
                    messages: vec![chat_msg("user", "很长很长的历史正文不许可出现在命令行")],
                    timeout_secs: 60,
                },
            )
            .await
            .unwrap();
        assert!(reply.text.contains("ARGV=阅读对话文件"), "reply: {reply:?}");
        assert!(reply.text.contains("chat.md"), "reply: {reply:?}");
        assert!(!reply.text.contains("很长很长的历史正文"), "完整历史不得上命令行: {reply:?}");
    }

    /// 非零退出：可重试 + stderr 尾部随失败说明（与任务通道 poll=Failed 同口径）。
    #[tokio::test]
    async fn chat_nonzero_exit_is_retryable_with_stderr_tail() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.error('CHAT-BOOM'); process.exit(3)", &[]);
        let err = adapter
            .chat(&cfg, &ChatEnvelope { session_id: "s-err".into(), messages: vec![], timeout_secs: 60 })
            .await
            .unwrap_err();
        assert!(err.retryable, "非零退出按可重试上报: {err}");
        assert!(err.msg.contains('3') && err.msg.contains("CHAT-BOOM"), "msg: {err}");
    }

    /// 配置类错误不可重试：非白名单命令 / repo_path 不存在（与 dispatch 同校验）。
    #[tokio::test]
    async fn chat_config_errors_are_not_retryable() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let env = || ChatEnvelope { session_id: "s-cfg".into(), messages: vec![], timeout_secs: 60 };
        let cfg = node_cfg(tmp.path(), "console.log('x')", &[("command", serde_json::json!("evil.exe"))]);
        let err = adapter.chat(&cfg, &env()).await.unwrap_err();
        assert!(!err.retryable && err.msg.contains("白名单"), "{err}");
        let mut bad_repo = node_cfg(tmp.path(), "console.log('x')", &[]);
        bad_repo["repo_path"] = serde_json::json!(tmp.path().join("no-such").display().to_string());
        let err = adapter.chat(&bad_repo, &env()).await.unwrap_err();
        assert!(!err.retryable && err.msg.contains("repo_path"), "{err}");
    }

    /// 截断纪律归 hub：适配器返回 stdout 原文，超 64KB 也不截断（写入点统一截断在 finish_turn）。
    #[tokio::test]
    async fn chat_returns_raw_stdout_without_truncation() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let cfg = node_cfg(tmp.path(), "console.log('x'.repeat(100000))", &[]);
        let reply = adapter
            .chat(&cfg, &ChatEnvelope { session_id: "s-big".into(), messages: vec![], timeout_secs: 60 })
            .await
            .unwrap();
        assert!(!reply.text.contains("截断"), "适配器不得截断: {}", &reply.text[..80]);
        assert_eq!(reply.text.trim_end().len(), 100000);
    }

    /// hub 判超时 = drop chat future（trait 内不轮询）：KillOnDrop 必须杀掉子进程树——
    /// 子进程若在 3000ms 后写标记文件，被杀则文件不出现。
    /// 驱动方式同生产（S3 调度循环）：chat 独占 spawn 成 task，hub 侧 abort = drop future。
    /// 余量口径：写入点 3000ms、abort 后只等 3200ms——「kill 失败」与「kill 成功但慢」
    /// 之间留量级级余量，负载下 node 启动/taskkill 落地的时序抖动吃不掉它。
    #[tokio::test]
    async fn chat_future_dropped_kills_child_process() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("chat-timeout-marker.txt");
        let script = format!(
            "setTimeout(function(){{require('fs').writeFileSync({},'alive')}},3000)",
            serde_json::to_string(&marker.display().to_string()).unwrap()
        );
        let cfg = node_cfg(tmp.path(), &script, &[]);
        let env = ChatEnvelope { session_id: "s-timeout".into(), messages: vec![], timeout_secs: 1800 };
        let stdout_path = tmp
            .path()
            .join(format!("{}-runs", tmp.path().display()))
            .join("chat-s-timeout")
            .join("stdout.txt");
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let adapter = CliAdapter::new();
            let r = adapter.chat(&cfg, &env).await;
            let _ = tx.send(r);
        });
        // 等 chat 走到 spawn（stdout.txt 已建 = 子进程已拉起）
        for _ in 0..200 {
            if stdout_path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(stdout_path.exists(), "chat 应已拉起子进程");
        // hub 超时：abort task = drop chat future（生产即 tokio::time::timeout elapsed 语义）
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let _ = rx.await; // Err(Cancelled)：chat 未完成
        // 越过脚本的 3000ms 写入点：进程被杀 → 标记文件不出现
        tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
        assert!(!marker.exists(), "子进程应在 future drop 时被杀（残留说明 KillOnDrop 失效）");
    }

    /// S6：cfg worktree=true 且会话 worktree 已建成（hub 首轮派发懒创建）→ chat cwd
    /// 落入会话 worktree；多轮 diff 在同一 worktree 累积（只此一个 session-* 目录）。
    #[tokio::test]
    async fn chat_runs_in_session_worktree_and_accumulates_across_turns() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
        let cfg = node_cfg(
            &repo,
            "unused",
            &[("worktree", serde_json::Value::Bool(true))],
        );
        let session_id = "abcdef12-3456-7890-abcd-ef1234567890";
        // 模拟 hub 首轮派发的懒创建 + 回填（生产在调度循环，此处直接调同一实现）
        let plan = plan_session_worktree(&cfg, session_id).unwrap();
        ensure_worktree(&plan.repo, &plan.dir, &plan.branch).unwrap();
        assert_eq!(plan.branch, "agent/abcdef12");
        assert!(plan.dir.ends_with(Path::new("session-abcdef12").join("wt")), "dir: {:?}", plan.dir);

        // 两轮 chat：子进程在 cwd 追加文件 → 两次改动落同一 worktree
        let env = || ChatEnvelope { session_id: session_id.into(), messages: vec![chat_msg("user", "x")], timeout_secs: 60 };
        let script1 = "require('fs').appendFileSync('accum.txt','TURN1\\n'); console.log('ok1')";
        let script2 = "require('fs').appendFileSync('accum.txt','TURN2\\n'); console.log('ok2')";
        let cfg1 = node_cfg(&repo, script1, &[("worktree", serde_json::Value::Bool(true))]);
        let cfg2 = node_cfg(&repo, script2, &[("worktree", serde_json::Value::Bool(true))]);
        assert_eq!(adapter.chat(&cfg1, &env()).await.unwrap().text, "ok1\n");
        assert_eq!(adapter.chat(&cfg2, &env()).await.unwrap().text, "ok2\n");
        let accum = std::fs::read_to_string(plan.dir.join("accum.txt")).unwrap();
        assert_eq!(accum, "TURN1\nTURN2\n", "多轮 diff 在同一 worktree 累积: {accum}");
        assert!(!repo.join("accum.txt").exists(), "改动不得落主仓");
        // chat.md 工件仍在 chat-<会话 id> 目录（hub 侧工件，不进 worktree）
        assert!(tmp.path().join(format!("{}-runs", repo.display())).join(format!("chat-{session_id}")).join("chat.md").exists());

        git(&["worktree", "remove", "--force", plan.dir.to_str().unwrap()]);
    }

    /// S6：dispatch 信封带会话 work_dir → 不另建任务 worktree，cwd 直落会话目录，
    /// 结果头部仍带 branch:/worktree: 约定行（fetch_result 的 worktree 口径）。
    #[tokio::test]
    async fn dispatch_with_session_work_dir_reuses_it() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
        let cfg = node_cfg(
            &repo,
            "require('fs').appendFileSync('from-task.txt','TASK\\n'); console.log('TASK-DONE')",
            &[("worktree", serde_json::Value::Bool(true))],
        );
        // 会话 worktree（hub 口径：首轮派发懒创建）
        let plan = plan_session_worktree(&cfg, "ffffeeee-1111-2222-3333-444444444444").unwrap();
        ensure_worktree(&plan.repo, &plan.dir, &plan.branch).unwrap();
        let mut task = envelope("99999999-8888-7777-6666-555555555555", "在会话里干活");
        task.work_dir = Some(plan.dir.display().to_string());
        task.work_dir_branch = Some(plan.branch.clone());

        let handle = adapter.dispatch(&cfg, &task).await.unwrap();
        let h = CliHandle::parse(&handle).unwrap();
        assert_eq!(h.work_dir, plan.dir.display().to_string(), "cwd 直落会话 worktree");
        assert_eq!(h.branch.as_deref(), Some("agent/ffffeeee"));
        assert!(h.worktree);
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(result.contains("branch: agent/ffffeeee"), "result: {result}");
        assert!(result.contains("TASK-DONE"), "result: {result}");
        // 不另建任务 worktree：runs 基址下会话目录复用，且无 <task_id>\wt 任务 worktree
        assert!(plan.dir.join("from-task.txt").exists(), "任务改动落会话 worktree");
        let runs_base = tmp.path().join(format!("{}-runs", repo.display()));
        assert!(!runs_base.join("99999999-8888-7777-6666-555555555555").join("wt").exists(),
            "不得创建每任务 worktree（<task_id>\\wt）");
        let git_cleanup = |args: &[&str]| {
            let _ = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
        };
        git_cleanup(&["worktree", "remove", "--force", plan.dir.to_str().unwrap()]);
    }

    /// C8：会话 worktree 被人工清理（目录/.git 不在）→ 派发侧按 plan 重建，
    /// 不把任务写进用户主仓（chat 路径只退 repo_path，派发侧退到那里会脏主仓）
    #[tokio::test]
    async fn dispatch_recreates_wiped_session_worktree() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
        let cfg = node_cfg(
            &repo,
            "require('fs').appendFileSync('rebuilt.txt','OK\\n'); console.log('REBUILT')",
            &[("worktree", serde_json::Value::Bool(true))],
        );
        let plan = plan_session_worktree(&cfg, "aaaabbbb-1111-2222-3333-444444444444").unwrap();
        ensure_worktree(&plan.repo, &plan.dir, &plan.branch).unwrap();
        // 用户手清：worktree 移除（分支保留）——目录与登记都不在了
        let out = std::process::Command::new("git")
            .arg("-C").arg(&repo)
            .args(["worktree", "remove", "--force", plan.dir.to_str().unwrap()])
            .output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(!plan.dir.exists());

        let mut task = envelope("bbbbcccc-2222-3333-4444-555555555555", "在会话里继续干活");
        task.work_dir = Some(plan.dir.display().to_string());
        task.work_dir_branch = Some(plan.branch.clone());
        let handle = adapter.dispatch(&cfg, &task).await.unwrap();
        let h = CliHandle::parse(&handle).unwrap();
        assert_eq!(h.work_dir, plan.dir.display().to_string(), "按 plan 重建会话 worktree");
        assert_eq!(h.branch.as_deref(), Some("agent/aaaabbbb"));
        assert!(h.worktree);
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        assert!(plan.dir.join("rebuilt.txt").exists(), "任务改动落重建的会话 worktree");
        assert!(!repo.join("rebuilt.txt").exists(), "不得落主仓");
        let _ = std::process::Command::new("git")
            .arg("-C").arg(&repo)
            .args(["worktree", "remove", "--force", plan.dir.to_str().unwrap()])
            .output();
    }

    /// C8 回落支：会话 worktree 缺失且无法重建（repo 非 git 仓）→ cwd 退 repo_path，
    /// 句柄不虚报 worktree/branch（结果头部不带 branch 行）
    #[tokio::test]
    async fn dispatch_falls_back_to_repo_when_rebuild_fails() {
        let adapter = CliAdapter::new();
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap(); // 故意不 git init
        let cfg = node_cfg(
            &repo,
            "console.log('NO-WT')",
            &[("worktree", serde_json::Value::Bool(true))],
        );
        let mut task = envelope("ccccdddd-3333-4444-5555-666666666666", "无 worktree 也能跑");
        task.work_dir = Some(tmp.path().join("runs/session-ccccdddd/wt").display().to_string());
        task.work_dir_branch = Some("agent/ccccdddd".into());
        let handle = adapter.dispatch(&cfg, &task).await.unwrap();
        let h = CliHandle::parse(&handle).unwrap();
        assert_eq!(h.work_dir, repo.display().to_string(), "重建失败回落 repo_path");
        assert!(h.branch.is_none(), "回落时不虚报分支");
        assert!(!h.worktree, "回落时结果头部不带 worktree 行");
        assert_eq!(wait_terminal(&adapter, &handle).await, RunState::Done);
        let result = adapter.fetch_result(&cfg, &handle).await.unwrap();
        assert!(!result.contains("branch:"), "result: {result}");
        assert!(result.contains("NO-WT"), "result: {result}");
    }
}
