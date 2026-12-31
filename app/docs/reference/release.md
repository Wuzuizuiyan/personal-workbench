# 公开发布与隐私检查

> status: active
> updated: 2026-12-31

## 交付范围

公开仓库只包含产品源码、通用维护文档和已审阅的示例。个人 AI 指令、笔记、工作日志、任务和会话、访问凭据、备份、导出与本机路径不进入发行版，也不能出现在任一公开提交中。使用虚构数据制作截图，逐张复核文字与元数据。

安装程序不向 AI 客户端写入配置。使用帮助只在设置中展示。三份流程示例仅在用户选择、预览并批准后写入本机。升级保留现有文件，不恢复用户删除的流程。不得从个人工作目录或用户的 Skill 目录生成产品模板。

## 开发和构建

以下命令在 `app` 中运行。需要 Node.js、Git、Rust、Tauri 构建环境。Windows 安装包校验需安装 7-Zip，可使用标准安装路径或 PATH 中的 `7z`。

桌面 `release:prepare` 和 `release:upload`（含 `--dual` 和异机 `--linux`）先执行[桌面与 MCP 对照](./mcp-parity.md)，再检查仓库、访问远端、构建或写出文件。脚本缺失、能力未登记、路由不符或缺少核对方法时立即停止。用 `npm run test:privacy` 在隔离副本中验证这五条路径，测试在首次 Git 查询前停止，不构建、不上传。

1. 在发布用的完整克隆中执行 `npm ci` 及 `npm run privacy:install`。它仅安装当前仓库的 Git pre-push 钩子，已有自定义钩子时停止。新克隆需单独安装。
2. `npm run privacy:check` 检查程序嵌入的文件、前端、模板、接口参考、示例插件、图标、权限和打包配置。`npm run test:privacy` 在隔离副本中验证污染样本会被拒绝。
3. Windows 下 `npm run build`、`build:daily`、`build:review` 自动检查输入和实际 EXE。`build` 还要解开 NSIS，核对文件清单，并逐字节比对包内程序，只允许 Tauri 在唯一的包类型标记里把 UNK 改为 NSS。`pack:review` 另有独立的验收包清单和解压校验。校验失败时即使目标目录留下文件，也不得交付。
4. 前端或内置资源变动后先看差异和实际内容。对确认可公开的文件运行 `npm run privacy:hash -- app/src-ui/index.html`（示例，路径相对仓库根），将输出的单项校验值写入 `app/scripts/release-assets.json`。文本统一 LF，生成的接口参考只忽略其来源摘要值，另有生成器一致性检查。不得批量采信工作目录内容来消除报错。

## Linux x86_64 桌面发行

在 Debian 12 amd64 上安装 `build-essential git file pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libssl-dev libdbus-1-dev librsvg2-dev libxdo-dev desktop-file-utils dpkg tar`，另备 Rust、Node.js 和 npm。Windows 免安装验收包不适用于 Linux。使用完整克隆和标准文件权限掩码 022。

- `npm run build` 编译正式程序并生成 `src-tauri/target/release/workbench-<版本>-amd64.deb`。安装包只允许有标准控制文件、程序、菜单入口和图标。校验程序架构、权限、清单、内置资源及程序原件，拒绝额外内容和安装脚本。
- 发布前在干净公开提交上执行 `npm run release:prepare`，检查独立目录内的安装包及校验值。在隔离的 Debian 桌面环境用 apt 安装，检验窗口、重开、退出和工作台 MCP。构建环境可直接执行 `npm run release:upload`。
- 若发布账号在另一台机器上，保留构建机独立复核的 SHA-256。只把这次生成的两个文件传到同一公开提交下的 `app/src-tauri/target/release/linux-<完整提交号>/`。在发布机上从 `app` 运行 `npm run release:upload -- --linux <原始SHA-256>`。此模式重查历史、远端标签、校验值、包内提交号及逐项内容，不复制登录凭据。安装包内容变化须回到构建机重新检查。

## 同一桌面版本发布两个平台

v0.9.0 和 v0.9.1 只允许双端一起上传。两个平台各自在同一干净公开提交运行 `npm run release:prepare`，分别保存已核对的 SHA-256。按上节说明传回 Linux 的两个文件。Windows 保留本次生成的 `publish-<完整提交号>-<随机后缀>` 目录和构建原件。

在 Windows 的 app 目录执行 `npm run release:prepare -- --dual <Windows暂存目录名> <Windows摘要> <Linux摘要>`。只填目录名和两份独立记录的 64 位小写十六进制摘要。检查会逐端复核目录、摘要、包内容和源码，生成仅含 EXE、DEB 和两行 SHA256SUMS.txt 的新目录。安装时只下载 Linux 包可用 `sha256sum --ignore-missing -c SHA256SUMS.txt`，确认目标包显示 OK。

获准发布并核实同名远端标签与空 Release 后，将上面的 `release:prepare` 换成 `release:upload`，保留同一组参数。脚本复查两包并一次提交三份附件。远端上传可能部分成功，失败后先核实远端附件，禁止覆盖或分平台补传。以下单端说明适用于独立发行的平台版本。

## 公开推送与上传

- 使用独立公开仓库，Git 身份使用 GitHub 隐私邮箱。提交后运行 `npm run privacy:source`。推送时按 Git 实际发送的引用检查其全部历史，核对初始公开版本之后的路径、文件内容、提交及标签元数据。删除后来出现的敏感文件不会清除历史。出现私人内容先停止发布，在干净分支重新整理可公开的变更。
- 公开源码以初始公开版本的路径与 `publish-check.mjs` 中明确审阅的新增项为限。链接、子模块、未经确认的图片和陌生路径均停止推送。新增资源要单独核实来源、用途及内容。未经审核不得更新允许项。
- `npm run release:prepare` 在干净的公开提交上重建并核验，输出独立目录，仅含安装包与 SHA256SUMS.txt。此命令不上传。人工上传到其他渠道时只选本次生成的这两个文件，重新比对校验值。
- 用户明确要求发布后，使用 `npm run release:upload`。需本机 GitHub CLI 已登录，版本对应的远端标签和 Release 已建立。该命令核对远端标签指向本地 HEAD，重新构建并检查，通过后上传两个指定文件，不覆盖已有附件。
- Git 钩子不接管网页拖放、直接调用其他上传工具或跳过钩子的操作。发布检查不能判断任意自然语言和图片中的私人信息，仍需逐项审阅。禁止绕过检查或上传整个目录。

## 独立插件与开发资料

独立附件需要 PowerShell 7（`pwsh`）。每个发行目标单独运行，在 `app` 下为 `npm run release:prepare --` 和 `npm run release:upload --` 追加表中对应参数。准备命令只在本机构建。上传前取得发布授权，核实远端标签指向本地提交，并创建对应的独立 Release。

| 目标 | 参数 | 标签 | 压缩包 |
| --- | --- | --- | --- |
| 工作流 | `--workflow` | `workflow-v2.7.1` | `workflow-2.7.1.zip` |
| 资料索引 | `--library` | `library-v1.0.0` | `library-1.0.0.zip` |
| 工作复盘 | `--retrospective` | `retrospective-v1.1.4` | `retrospective-1.1.4.zip` |
| 插件开发资料 | `--plugin-author-kit` | `plugin-author-kit-v0.6.0` | `plugin-author-kit-0.6.0.zip` |

新版工作流 2.7.1 与工作复盘 1.1.4 互相核对版本。工作流 2.7.0 仍配套工作复盘 1.1.3。保留工作流 2.6.0 时请配套使用工作复盘 1.1.2，工作流 2.5.0 仍配套工作复盘 1.1.1。已发布的资料索引和插件开发资料保留上表原版本，独立发布时再按对应源码核对。插件版本取自选定公开提交的清单，开发资料打包时使用对应提交的桌面版本。团队服务通过[独立源码构建](./team-service.md#从源码单独构建)。插件压缩包在插件编号目录下保留清单、模块、资源和使用说明，工作流另带命令行入口及连接模块。源码测试和说明图不入包。开发包根目录保留使用说明，另附插件与 MCP 接口文档及完整资料索引插件。不要从用户插件目录、本机偏好或授权文件取材。

打包程序逐份核对 Git 内容与发行清单，重开 ZIP 检查成员路径和字节。上传时重新打包并核对远端标签，只交付指定 ZIP 与 `SHA256SUMS.txt`，不会替换已有附件。
