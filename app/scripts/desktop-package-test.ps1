# 直接从 desktop-pack 输出目录测试两份 .cmd。只启动独立临时 LOCALAPPDATA 下的窗口。
param([Parameter(Mandatory)][string]$Unpacked, [string]$OutputDir)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$target = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\target')).Path
$bundle = (Resolve-Path -LiteralPath $Unpacked).Path
$relative = $bundle.Substring($target.Length)
if (-not $bundle.StartsWith($target + '\', [StringComparison]::OrdinalIgnoreCase) -or
    $relative -notmatch '^\\review-[A-Za-z0-9]{6}\\unpacked$') { throw '只接受本仓打包测试目录' }
$exe = (Resolve-Path -LiteralPath (Join-Path $bundle 'app\workbench.exe')).Path
if ((Get-FileHash -LiteralPath $exe).Hash -ne (Get-FileHash -LiteralPath (Join-Path $target 'release\workbench.exe')).Hash) {
    throw '验收程序与刚构建的文件不一致'
}
$root = Join-Path ([IO.Path]::GetTempPath()) ('wb-package-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $root
if (-not $OutputDir) { $OutputDir = Join-Path $root 'shots' }
$null = [IO.Directory]::CreateDirectory($OutputDir)
$env:LOCALAPPDATA=$root
$env:WORKBENCH_DB_PATH=Join-Path $root 'forbidden.db'
$env:WORKBENCH_DATA_DIR=Join-Path $root 'forbidden'
$env:WORKBENCH_REVIEW_ENTRY=''
$probe = & $exe --isolation-probe | Out-String
if ($probe -notmatch 'WORKBENCH_REVIEW_V1') { throw '缺少验收专属保护' }
function Get-PackageInstance {
    return @(Get-Process -Name workbench -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
}
function Test-PackageEntry([string]$Mode, [string]$Entry, [string]$Title) {
    if (@(Get-PackageInstance).Count) { throw '当前解压目录已有实例在运行' }
    $start = Get-Date
    # 真正调用包内入口。启动之前校验目录和 EXE，唯一实例、开始时间与窗口标题都匹配才操作。
    & (Join-Path $bundle $Entry)
    if ($LASTEXITCODE -ne 0) { throw "无法运行 $Entry" }
    $expected = "个人工作台 · $Title"
    for ($i=0; $i -lt 90; $i++) {
        $instances = @(Get-PackageInstance)
        if ($instances.Count -eq 1 -and $instances[0].StartTime -ge $start -and $instances[0].MainWindowTitle -eq $expected) { break }
        Start-Sleep -Milliseconds 180
    }
    if ($i -eq 90) { throw "未找到本轮唯一的 $expected 窗口" }
    $instance = $instances[0]
    $marker = Join-Path $root "test-$($instance.Id).marker"
    [IO.File]::WriteAllText($marker,'isolated')
    try {
        if (-not (Test-Path -LiteralPath (Join-Path $root "WorkbenchReview\20261217\$Mode\.trial.json"))) { throw '缺少工作区标记' }
        if ((Test-Path -LiteralPath $env:WORKBENCH_DB_PATH) -or (Test-Path -LiteralPath $env:WORKBENCH_DATA_DIR)) { throw '错误继承正式目录' }
        $windowTest = Join-Path $PSScriptRoot 'desktop-window-test.ps1'
        & powershell.exe -NoProfile -NonInteractive -File $windowTest -WindowId $instance.Id -Executable $exe -Root $root -OutputDir $OutputDir -Stage $Mode
        if ($LASTEXITCODE -ne 0) { throw "UI 自动化未通过 $Entry" }
        Write-Output "通过 $Entry / $expected"
    } finally {
        if (-not $instance.HasExited -and $instance.Path -eq $exe -and $instance.StartTime -ge $start -and (Test-Path -LiteralPath $marker)) {
            $instance.Kill()
            $null=$instance.WaitForExit(10000)
        }
    }
}
Test-PackageEntry 'sample' '开始验收.cmd' '样例验收'
Test-PackageEntry 'empty' '空白体验.cmd' '空白体验'
Test-PackageEntry 'sample' '开始验收.cmd' '样例验收'
Write-Output "隔离验收成功 $root"
