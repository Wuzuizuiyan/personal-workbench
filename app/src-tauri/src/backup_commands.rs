//! 备份/恢复 GUI 命令薄壳（注册由主 agent 统一接入）。

use crate::backup::{self, BackupCreated, BackupPreview, BackupProgress, RestoreResult};
use crate::commands::AppState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::State;

struct Operation {
    id: u64,
    cancel: Arc<AtomicBool>,
}

static OPERATION: Mutex<Option<Operation>> = Mutex::new(None);
static PREVIEWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// preview 最多 2 个并发；超出明确拒绝，不排队占 GUI 线程。
const MAX_PREVIEWS: usize = 2;

/// Guard 必须随 spawn_blocking 闭包移动到真实工作结束；UI future 被丢弃不会释放 BUSY。
pub(crate) struct OpGuard(u64);

impl Drop for OpGuard {
    fn drop(&mut self) {
        if let Ok(mut op) = OPERATION.lock() {
            if op.as_ref().is_some_and(|o| o.id == self.0) {
                *op = None;
                backup::clear_backup_progress();
            }
        }
    }
}

pub(crate) fn begin_op(id: u64) -> Result<(OpGuard, Arc<AtomicBool>), String> {
    if id == 0 {
        return Err("operationId 不能为 0".into());
    }
    let mut op = OPERATION
        .lock()
        .map_err(|_| "备份操作状态锁中毒".to_string())?;
    if op.is_some() {
        return Err("已有备份/恢复操作在进行".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *op = Some(Operation {
        id,
        cancel: cancel.clone(),
    });
    backup::clear_backup_progress();
    Ok((OpGuard(id), cancel))
}

pub(crate) fn cancel_op(operation_id: u64) -> Result<(), String> {
    let op = OPERATION
        .lock()
        .map_err(|_| "备份操作状态锁中毒".to_string())?;
    let Some(current) = op.as_ref() else {
        return Err("当前没有可取消的备份/恢复等待".into());
    };
    if current.id != operation_id {
        return Err("operationId 已过期，不能取消下一任务".into());
    }
    current.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

fn err(e: anyhow::Error) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn create_full_backup(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    destination: String,
    kind: Option<String>,
    operation_id: u64,
) -> Result<BackupCreated, String> {
    crate::desktop::require_main_window(&window)?;
    let (guard, cancel) = begin_op(operation_id)?;
    let db_path = state.db_path.clone();
    let destination = std::path::PathBuf::from(destination);
    let kind = kind.unwrap_or_else(|| "full".into());
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        backup::create_backup(
            &db_path,
            &destination,
            &kind,
            "gui-backup",
            Duration::from_secs(300),
            Some(&cancel),
        )
    })
    .await;
    joined.map_err(|e| e.to_string())?.map_err(err)
}

struct PreviewGuard;
impl Drop for PreviewGuard {
    fn drop(&mut self) {
        PREVIEWS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn preview_backup_file(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    path: String,
) -> Result<BackupPreview, String> {
    crate::desktop::require_main_window(&window)?;
    let n = PREVIEWS.fetch_add(1, Ordering::SeqCst);
    if n >= MAX_PREVIEWS {
        PREVIEWS.fetch_sub(1, Ordering::SeqCst);
        return Err("同时进行的备份预览已达上限，请等待现有预览完成".into());
    }
    let guard = PreviewGuard;
    let db_path = state.db_path.clone();
    let path = std::path::PathBuf::from(path);
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        backup::preview_backup(&db_path, &path)
    })
    .await;
    joined.map_err(|e| e.to_string())?.map_err(err)
}

#[tauri::command]
pub async fn restore_full_backup(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    path: String,
    package_sha256: String,
    operation_id: u64,
) -> Result<RestoreResult, String> {
    crate::desktop::require_main_window(&window)?;
    let (guard, cancel) = begin_op(operation_id)?;
    let db_path = state.db_path.clone();
    let path = std::path::PathBuf::from(path);
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        backup::restore_backup(
            &db_path,
            &path,
            &package_sha256,
            "gui-restore",
            Duration::from_secs(300),
            Some(&cancel),
        )
    })
    .await;
    joined.map_err(|e| e.to_string())?.map_err(err)
}

#[tauri::command]
pub fn backup_progress(
    window: tauri::WebviewWindow,
    operation_id: u64,
) -> Result<Option<BackupProgress>, String> {
    crate::desktop::require_main_window(&window)?;
    progress(operation_id)
}

pub(crate) fn progress(operation_id: u64) -> Result<Option<BackupProgress>, String> {
    let op = OPERATION
        .lock()
        .map_err(|_| "备份操作状态锁中毒".to_string())?;
    let Some(current) = op.as_ref() else {
        return Err("当前没有备份/恢复操作".into());
    };
    if current.id != operation_id {
        return Err("operationId 不属于当前备份/恢复".into());
    }
    // 持锁读取 progress，避免检查 id 后新 op 开始而读到它。
    Ok(backup::current_backup_progress())
}

#[tauri::command]
pub fn cancel_backup_wait(
    window: tauri::WebviewWindow,
    operation_id: u64,
) -> Result<(), String> {
    crate::desktop::require_main_window(&window)?;
    cancel_op(operation_id)
}

/// 启动接线：在打开业务连接前调用；未完成 journal 会回滚到恢复前状态。
pub fn startup_recover_pending(db_path: &std::path::Path) -> anyhow::Result<()> {
    backup::recover_pending_restore(db_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    static OP_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn operation_guard_survives_until_worker_and_stale_id_cannot_cancel() {
        let _serial = OP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (g1, c1) = begin_op(101).unwrap();
        assert!(begin_op(102).is_err(), "单操作互斥");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            assert!(!c1.load(Ordering::SeqCst));
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(g1);
            done_tx.send(()).unwrap();
        });
        assert!(begin_op(102).is_err(), "worker 未结束前 BUSY 不得释放");
        // 过期 id 不能取消当前操作。
        {
            let op = OPERATION.lock().unwrap();
            assert_eq!(op.as_ref().unwrap().id, 101);
        }
        done_rx.recv().unwrap();
        worker.join().unwrap();
        let g2 = begin_op(102).unwrap();
        drop(g2);
        assert!(OPERATION.lock().unwrap().is_none(), "worker 完成后才允许下一操作");
    }

    #[test]
    fn panic_worker_drops_guard_and_clears_busy() {
        let _serial = OP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _cancel) = begin_op(201).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = guard;
            panic!("worker panic");
        }));
        assert!(result.is_err());
        let g2 = begin_op(202).unwrap();
        drop(g2);
        assert!(
            OPERATION.lock().unwrap().is_none(),
            "panic 后 Must 释放 operation/BUSY"
        );
    }

    #[test]
    fn cancel_requires_matching_id_and_has_no_cross_operation_effect() {
        let _serial = OP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _c) = begin_op(301).unwrap();
        assert!(cancel_op(301).is_ok());
        assert!(cancel_op(302).is_err());
        drop(g);
        assert!(cancel_op(301).is_err());
    }
}
