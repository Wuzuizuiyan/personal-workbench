mod transfer;
use anyhow::{ensure, Context, Result};
use rmcp::ServiceExt;
use std::{
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::PathBuf,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
};
use workbench_server::{
    admin::{self, configured},
    api,
    mcp::WorkbenchMcp,
};

async fn bridge(socket: PathBuf) -> Result<()> {
    let socket = UnixStream::connect(socket)
        .await
        .context("工作台服务未运行")?;
    let (mut input, mut output) = socket.into_split();
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    tokio::select! {
        result=tokio::io::copy(&mut stdin,&mut output)=>{result?;output.shutdown().await?;}
        result=tokio::io::copy(&mut input,&mut stdout)=>{result?;stdout.flush().await?;}
    }
    Ok(())
}

async fn mcp(path: PathBuf, socket: PathBuf) -> Result<()> {
    if let Ok(m) = fs::symlink_metadata(&socket) {
        ensure!(m.file_type().is_socket(), "拒绝替换普通文件");
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o660))?;
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(64));
    loop {
        let permit = semaphore.clone().acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let path = path.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let future = WorkbenchMcp::new(path).serve(stream.into_split());
            if let Ok(Ok(service)) = tokio::time::timeout(Duration::from_secs(30), future).await {
                let _ = service.waiting().await;
            }
        });
    }
}

async fn serve(db: PathBuf, backups: PathBuf) -> Result<()> {
    let _lock = {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(db.with_extension("service.lock"))?;
        lock.try_lock().context("工作台服务已运行")?;
        lock
    };
    admin::prepare(&db, &backups)?;
    let copy = db.clone();
    tokio::spawn(async move {
        loop {
            let c = copy.clone();
            let b = backups.clone();
            let result = tokio::task::spawn_blocking(move || admin::rotate(&c, &b)).await;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("备份校验失败，请检查备份卷");
            }
            tokio::time::sleep(Duration::from_secs(1800)).await;
        }
    });
    let addr = std::env::var("WORKBENCH_BIND").unwrap_or_else(|_| "127.0.0.1:18443".into());
    let cert = configured("WORKBENCH_CERT")?;
    let key = configured("WORKBENCH_KEY")?;
    // PID 1 in a minimal container must explicitly accept Docker's SIGTERM.
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let socket = configured("WORKBENCH_SOCKET")?;
    tokio::select! {
        r=api::https(db.clone(), &addr, &cert, &key)=>r,
        r=mcp(db,socket)=>r,
        _=term.recv()=>Ok(()),
        r=tokio::signal::ctrl_c()=>{r?;Ok(())}
    }
}

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [mode, socket] = args.as_slice() {
        if mode == "mcp" {
            return bridge(PathBuf::from(socket)).await;
        }
    }
    let db = configured("WORKBENCH_DB")?;
    match args.first().map(String::as_str) {
        Some("init")=>admin::init(&db,args.get(1).is_some_and(|s|s=="--empty"))?,
        Some("serve")=>serve(db,configured("WORKBENCH_BACKUPS")?).await?,
        Some("issue")=>println!("{}",admin::issue(&db)?),
        Some("devices")=>admin::devices(&db)?,
        Some("revoke")=>admin::revoke(&db,args.get(1).context("需要设备 ID")?)?,
        Some("snapshot")=>admin::snapshot(&db,args.get(1).context("缺少快照路径")?.as_ref())?,
        Some("restore")=>admin::restore(args.get(1).context("缺少快照路径")?.as_ref(),&db)?,
        Some("backup-stream")=>transfer::export(&db,&configured("WORKBENCH_BACKUPS")?)?,
        Some("restore-stream")=>transfer::restore(&db)?,
        _=>anyhow::bail!("init [--empty] | serve | mcp SOCKET | issue | devices | revoke ID | snapshot FILE | restore FILE | backup-stream | restore-stream"),
    }
    Ok(())
}
