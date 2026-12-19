# 个人工作台单人自托管

> status: active
> updated: 2026-12-20

桌面端可以单独使用。需要让多台个人设备共用一个空间时，请在自己管理的可信网络中单独部署 Linux 服务端。当前采用单人空间，任何有权使用该空间的设备或本机 MCP 客户端都可读写空间里的业务记录。

## 部署前检查

### 服务器接口

服务端源码构建需要同级目录 `app/workbench-core` 和 `app/workbench-mcp`，无需桌面程序源码、Tauri 或前端依赖。保留三个包各自的清单和锁文件。Linux 在 `app/server` 下用 `cargo build --release --locked` 构建，`cargo test --locked` 测试。执行 `python3 tests/independent.py target/release/workbench-server` 可用隔离目录测试 TLS、独立 MCP、重复提交、服务重启、快照恢复和撤权。依赖 Python 3 和 OpenSSL。

服务进程同时维护 HTTPS 设备接口和同机 Unix 套接字。套接字只交给获准使用整套空间的本机账号。Codex 通过 `workbench-server mcp <套接字路径>` 使用 stdio。与桌面工具相比，去掉 `get_setting` 和旧助理的四项历史工具，保留 37 项日常业务工具和 7 种资源。读取模板限管理员在 WORKBENCH_RULES 指定的只读通用任务规范。写工具额外支持可选 request_id，同一调用重试必须复用原编号和相同输入。

管理命令使用 WORKBENCH_DB 指定服务端文件。init 创建待首次同步的空空间，init --empty 接受直接从空白开始。serve 读取 WORKBENCH_BIND、WORKBENCH_CERT、WORKBENCH_KEY、WORKBENCH_SOCKET 和 WORKBENCH_BACKUPS。issue 签发十分钟单次配对码，输出仅交给设备。devices 查看绑定，revoke 后接设备编号撤权。snapshot 写入新文件，restore 从快照恢复到**新的**空目标并作废全部凭据和旧代次。自动保留 7 个日快照和 4 个周快照，独立介质需由部署者提供。

协议 v1 的 GET /v1/info 提供无个人内容的连通性检查。其余操作使用 POST /v1/ 加上 pair、status、snapshot、changes、operations、receipt 或 unpair。每个请求携带协议版本，配对后须同时匹配凭据、设备、空间和代次。changes 按事务分页，每页最多 100 笔。首次快照和单次请求限制 48 MiB，超限停止并保留本地原件。网络错误后先查询回执，过期版本须重新核对，禁止跳过证书验证。

### Windows 设备

日用入口在设置页。运维诊断可通过 `workbench.exe --sync-admin` 向标准输入传入单个 JSON 对象并关闭输入。标准输出返回一个 JSON 对象，失败时进程退出码为 1。不要把一次性口令放入参数、环境变量、脚本、日志或工作台记录。业务操作仍由工作台原有工具处理。

| action | 用法 |
|---|---|
| status | 本机模式、空间、设备、游标、待发数、冲突数、上次完全同步时间和需手动处理的错误。临时网络错误只在发起操作的进程内保留 |
| pair | 传 address、name、ticket。只注册设备并取预览，未上传本机业务数据。支持系统信任的 HTTPS 一次性码或携带私有根证书的 WB1 配对信息 |
| preview、confirm | 重新预览，或传入预览返回的 preview 指纹确认。两端变化会使指纹失效。首次应用前自动创建完整备份并校验 |
| run、verify | 立即双向交换，或在同一位置逐行核对九类业务内容、版本和关联。核对通过才返回 verified、汇总和摘要 |
| pause、resume | 暂停网络，保留本机捕获，恢复时追平 |
| detach | 默认撤销当前设备并保留两份业务内容。未发送时需先同步或显式选择 keep_local。离线解除须传 offline，并到服务端单独撤权。若仍有冲突，离线解除时同时传 keep_local 可保留草稿，须在本机处理完再配对 |

本版本采用北京时间。服务器业务时钟独立于主机时区。桌面配对及同步检查当前时差为 UTC+8，系统时差不匹配时保留本地数据并提示。仅本机模式沿用原系统时区。

## 从测试空间开始

1. 在 Linux 主机上使用独立普通账号。准备服务专用目录、单独的备份目录和受限的套接字父目录。证书必须覆盖设备实际访问的主机名或地址，私钥仅授权给服务账号。请限制访问来源，避免直接暴露公网端口。
2. 设置下面的环境变量。示例将测试地址绑定到回环接口，只允许同机测试。多设备连接需要另行指定可信网络地址、按证书和网络边界配置访问。不要把密钥或配对码存入仓库。
3. 设置好环境后，在 `app/server` 运行下面的命令。新空间只运行一次 `init`，正常重启用 `serve`。如果要从 Windows 设备导入已有业务数据，请使用不带 `--empty` 的 `init`。

```sh
umask 077
export WORKBENCH_DB="$INSTANCE/data/space.db"
export WORKBENCH_BACKUPS="$INSTANCE/backups"
export WORKBENCH_SOCKET="$INSTANCE/run/space.sock"
export WORKBENCH_BIND="127.0.0.1:18443"
export WORKBENCH_CERT="$INSTANCE/tls/server.pem"
export WORKBENCH_KEY="$INSTANCE/tls/server.key"
./target/release/workbench-server init
./target/release/workbench-server serve
```

`INSTANCE` 必须事先指向专用绝对路径。另开终端，以同一账号、同一环境运行 `./target/release/workbench-server issue`，将一次性码通过可信通道送到要配对的设备。使用该方式时，设备必须已信任服务器证书。打开桌面设置中的同步入口，填写 HTTPS 地址、设备名称和配对码，预览后再确认。无需为普通本机使用配置服务器或外部 AI 客户端。

## 同步与恢复

同步内容包括项目、板块、里程碑、待办、随手记、待决定、报告正文、链接和链接文件夹。普通链接中的本机路径会以文字出现在其他设备上，文件本身不会上传。设置、凭据、插件和本机流程文件由各设备单独管理。首轮同步前请备份两端，配对时检查同名记录和路径。冲突需在界面核对，暂停期间的编辑保存在本机。

迁移或回退前先停止写入。使用 `workbench-server snapshot <新文件>` 备份，将备份安全地保存到独立介质。恢复时为 `WORKBENCH_DB` 指定新的目标，运行 `workbench-server restore <快照>`。核对数据后重新配对，保留原空间，避免两个进程同时写入同一数据文件。若有更新后的改动，请在使用升级前备份回退之前另行保存。

## 写入入口与对照样本

| 来源 | 覆盖 | 验证 |
|---|---|---|
| 主窗口命令、本机 stdio、服务器 stdio | 项目、板块、里程碑、待办、随手记、决定、报告 B 层、链接文件夹和链接 | 按 ID 回读，核对历史完成时间、删除标记、未排期和归档。报告 A 层单独重算 |
| 桌面排序、拖动、状态变更、删除、决定转任务 | 同一事务的多个对象、最终状态、父子关系 | 重试后不重复派生或翻转，无孤立引用。旧助理指派与会话仅本机保留 |
| 同步接收 | 远端完成、本地编辑、同时改同一字段 | 验证刷新、草稿、回放去重、冲突和游标连续性 |
| 导入、初始化、恢复、旧版进程 | 升级前快照、迁移、历史恢复和撤权 | 不将旧凭据或队列克隆到新设备。未绑定时不访问网络 |

合成样本使用一个项目、一个板块、一个里程碑、两条任务、随手记及派生决定、日/周报告、两级文件夹和一个链接。让客户端 A 完全退出，断开原远程会话，从独立客户端完成第一条任务、解决决定并追加报告。服务重启后再启动 A，对比第二个空客户端 B。另测服务器不可达时 A、B 的独立写入。
