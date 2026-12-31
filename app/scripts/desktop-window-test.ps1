# 仅由 desktop-ui-test.mjs 调用。限定隔离目录令牌和本次子进程句柄，不使用全局按键或鼠标。
param([int]$WindowId, [string]$Executable, [string]$Root, [string]$Today, [string]$OutputDir, [string]$Stage)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
if (-not (Test-Path -LiteralPath (Join-Path $Root "test-$WindowId.marker"))) { throw '缺少隔离标记' }
$process = Get-Process -Id $WindowId
if ($process.Path -ne $Executable -or $process.ProcessName -ne 'workbench') { throw '验收实例不匹配' }
if ($Stage -eq 'hidden') {
    # 必须先有已创建的主窗，避免把尚未启动判成静默驻留。
    Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class HiddenTrial {
    public static bool UnexpectedChat;
    private delegate bool Callback(IntPtr h, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback cb, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out int id);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,StringBuilder text,int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    public static IntPtr MainFor(int pid) {
        IntPtr result=IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr data) {
            int id; GetWindowThreadProcessId(h,out id);
            if (id!=pid) return true;
            var title=new StringBuilder(80); GetWindowText(h,title,80);
            if (title.ToString() == "会话") UnexpectedChat=true;
            if (title.ToString().StartsWith("个人工作台")) result=h;
            return true;
        },IntPtr.Zero);
        return result;
    }
}
'@
    for ($i=0; $i -lt 90; $i++) {
        $hidden = [HiddenTrial]::MainFor($WindowId)
        if ($hidden -ne [IntPtr]::Zero) { break }
        if ($process.HasExited) { throw '静默实例提前退出' }
        Start-Sleep -Milliseconds 200
    }
    Start-Sleep -Milliseconds 900
    $hidden = [HiddenTrial]::MainFor($WindowId)
    if ([HiddenTrial]::UnexpectedChat) { throw '后台仍有旧会话窗口' }
    if ($hidden -eq [IntPtr]::Zero -or $process.HasExited -or [HiddenTrial]::IsWindowVisible($hidden)) { throw '未找到隐藏的主窗口' }
    exit 0
}
for ($i=0; $i -lt 60 -and -not $process.MainWindowHandle; $i++) {
    Start-Sleep -Milliseconds 150
    $process.Refresh()
}
$handle = $process.MainWindowHandle
if (-not $handle) { throw '未找到本次工作台窗口' }

Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class TrialWindow {
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr hwnd,int cmd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd,IntPtr hdc,uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd,out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd,out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd,IntPtr order,int x,int y,int w,int h,uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left,Top,Right,Bottom; }
}
'@
$null = [TrialWindow]::SetProcessDPIAware()
$window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
$scope = [System.Windows.Automation.TreeScope]::Descendants
function Get-TrialControls([string]$Kind) {
    if ($process.HasExited) { throw '隔离试用进程已退出' }
    $type = [System.Windows.Automation.ControlType]::$Kind
    $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,$type)
    return $window.FindAll($scope,$condition)
}
function Find-TrialControl([string]$Name,[string]$Kind='Button') {
    for ($i=0; $i -lt 16; $i++) {
        $controls = @(Get-TrialControls $Kind)
        foreach ($control in $controls) {
            if ($control.Current.Name -match $Name -and $control.Current.IsEnabled) { return $control }
        }
        Start-Sleep -Milliseconds 180
    }
    $labels = ($controls | ForEach-Object { $_.Current.Name }) -join ' | '
    throw "未找到 $Kind $Name / 当前控件 $labels"
}
function Invoke-TrialAction([string]$Name,[string]$Kind='Button') {
    # 改主题及调整窗口时 WebView 会重绘，只允许重新查找无写入的导航入口。
    for ($tryIndex=0; $tryIndex -lt 3; $tryIndex++) {
        try {
            $button = Find-TrialControl $Name $Kind
            $pattern = $null
            if ($button.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)) {
                $pattern.Invoke()
            } elseif ($button.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)) {
                $pattern.Toggle()
            } elseif ($Kind -eq 'ComboBox' -and $button.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)) {
                $pattern.Expand()
            } elseif ($Kind -eq 'ListItem' -and $button.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)) {
                $pattern.Select()
            } else { throw "控件不支持预期操作 $Kind / $Name" }
            break
        } catch {
            $cause=$_.Exception.GetBaseException()
            if ($tryIndex -ge 2 -or $cause.GetType().Name -ne 'ElementNotAvailableException' -or $Name -notmatch '^\^继续工作|提交试玩包|打磨渡船|查看任务|日视图|查看完成任务|回港后要展示航线吗|镜片旋转需要吸附吗|^\^日历') {
                throw "操作失败 $Name / $cause"
            }
            Start-Sleep -Milliseconds 350
        }
    }
    Start-Sleep -Milliseconds 245
}
function Set-TrialInput([string]$Name, [string]$Text, [string]$Kind='ComboBox') {
    $inputField = Find-TrialControl $Name $Kind
    $inputField.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Text)
    Start-Sleep -Milliseconds 400
}
function Set-TrialSize([int]$Width,[int]$Height) {
    $client = New-Object TrialWindow+Rect
    $rect = New-Object TrialWindow+Rect
    $scale = [TrialWindow]::GetDpiForWindow($handle) / 96.0
    $null = [TrialWindow]::GetClientRect($handle,[ref]$client)
    $null = [TrialWindow]::GetWindowRect($handle,[ref]$rect)
    $w = [int]($Width * $scale + $rect.Right - $rect.Left - $client.Right)
    $h = [int]($Height * $scale + $rect.Bottom - $rect.Top - $client.Bottom)
    if (-not [TrialWindow]::SetWindowPos($handle,[IntPtr]::Zero,0,0,$w,$h,22)) { throw '调整窗口大小失败' }
    Start-Sleep -Milliseconds 350
}
function Save-TrialView([string]$Name) {
    $current = @(Get-TrialControls 'Button')
    if (-not $current.Count) { throw "空白窗口 $Name" }
    if (@($current | Where-Object { $_.Current.Name -match '^(助理|会话面板|前往助理页|创建助理|新建会话|设置密钥|派发任务|查看请求|待审批)' }).Count) {
        throw "页面仍有已移除的内置助理操作 $Name"
    }
    if (($current | Where-Object { $_.Current.Name -eq '重试' -and $_.Current.AutomationId -ne 'migration-retry' }).Count -gt 0) { throw "页面加载失败 $Name" }
    Write-Output "核验 $Name ($($current.Count))"
    if (-not $OutputDir) { return }
    Start-Sleep -Milliseconds 400
    $rect = New-Object TrialWindow+Rect
    $null = [TrialWindow]::GetClientRect($handle,[ref]$rect)
    $bmp = [Drawing.Bitmap]::new($rect.Right,$rect.Bottom)
    $canvas = [Drawing.Graphics]::FromImage($bmp)
    $hdc = $canvas.GetHdc()
    try {
        if (-not [TrialWindow]::PrintWindow($handle,$hdc,3)) { throw "窗口截图失败 $Name" }
    } finally { $canvas.ReleaseHdc($hdc); $canvas.Dispose() }
    $bmp.Save((Join-Path $OutputDir "$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
    $scale = [TrialWindow]::GetDpiForWindow($handle) / 96.0
    if ($scale -gt 1) {
        $thumb = [Drawing.Bitmap]::new($bmp,[int]($rect.Right / $scale),[int]($rect.Bottom / $scale))
        $thumb.Save((Join-Path $OutputDir "$Name-preview.png"),[Drawing.Imaging.ImageFormat]::Png)
        $thumb.Dispose()
    }
    $bmp.Dispose()
}
try {
    if ($Stage -eq 'minimize') {
        $null = Find-TrialControl '^视觉风格 · 铅印'
        $null = [TrialWindow]::ShowWindowAsync($handle,6)
        for ($i=0; $i -lt 40 -and -not [TrialWindow]::IsIconic($handle); $i++) { Start-Sleep -Milliseconds 150 }
        Start-Sleep -Milliseconds 750
        if (-not [TrialWindow]::IsWindowVisible($handle) -or -not [TrialWindow]::IsIconic($handle) -or $process.HasExited) { throw '最小化后主窗未留在任务栏' }
    }
    if ($Stage -eq 'close') {
        if (-not $process.CloseMainWindow()) { throw '未能向隔离主窗口发送关闭请求' }
        for ($i=0; $i -lt 40 -and [TrialWindow]::IsWindowVisible($handle); $i++) { Start-Sleep -Milliseconds 150 }
        if ([TrialWindow]::IsWindowVisible($handle) -or $process.HasExited) { throw '关闭后没有保留托盘进程' }
    }
    if ($Stage -eq 'restored') {
        $null = Find-TrialControl '^视觉风格 · 铅印'
        if ([TrialWindow]::IsIconic($handle)) { throw '手动启动未还原主窗口' }
    }
    if ($Stage -eq 'sample') {
        $null = Find-TrialControl '^继续工作$'
        $null = Find-TrialControl '^打磨渡船靠岸手感'
        Save-TrialView 'sample'
    }
    if ($Stage -eq 'empty') {
        $null = Find-TrialControl '今天还没有安排任务' 'Text'
        Save-TrialView 'empty'
        Invoke-TrialAction '^新建板块$'
        $null=Find-TrialControl '^新板块名称$' 'Edit'
        Invoke-TrialAction '^全景$'
        Invoke-TrialAction '^新建项目$'
        Set-TrialInput '新项目名称' '晚风山谷' 'Edit'
        Invoke-TrialAction '^创建项目$'
        $null=Find-TrialControl '晚风山谷'
        Invoke-TrialAction '^全景$'
        $null=Find-TrialControl '^新建任务$'
        Save-TrialView 'with-project'
    }
    if ($Stage -eq 'home') {
        $null = Find-TrialControl '^继续工作$'
        Invoke-TrialAction '^视觉风格 · 铅印'
        $null = Find-TrialControl '^视觉风格 · 光谱'
        Start-Sleep -Milliseconds 850
        Save-TrialView 'home'
        Invoke-TrialAction '^视觉风格 · 光谱'
        $null = Find-TrialControl '^视觉风格 · 铅印'
        Save-TrialView 'press'
        Invoke-TrialAction '^视觉风格 · 铅印'
        $null = Find-TrialControl '^视觉风格 · 光谱'
        Start-Sleep -Milliseconds 600
        Invoke-TrialAction '^继续工作$'
        $null = Find-TrialControl '^记录进展$'
        Save-TrialView 'detail'
        Invoke-TrialAction '^关闭任务面板$'
        Invoke-TrialAction '^查找$'
        Set-TrialInput '在全部项目中搜索' '试玩包'
        Save-TrialView 'search'
        Invoke-TrialAction '^关闭搜索$'
        Invoke-TrialAction '^随手记$'
        Save-TrialView 'capture'
        Invoke-TrialAction '^收起$'
        Invoke-TrialAction '^主题'
        Invoke-TrialAction '^主题'
        Set-TrialSize 900 600
        Save-TrialView 'home-dark'
        Invoke-TrialAction '^视觉风格 · 光谱'
        Save-TrialView 'press-dark'
        Invoke-TrialAction '^视觉风格 · 铅印'
        Invoke-TrialAction '^主题'
        Invoke-TrialAction '^主题'
        Set-TrialSize 1180 800
        Start-Sleep -Milliseconds 600
        Invoke-TrialAction '^提交试玩包 .*查看任务$'
        $null = Find-TrialControl '^开始处理$'
        Invoke-TrialAction '^开始处理$'
        $null = Find-TrialControl '^退回待办$'
        Invoke-TrialAction '^关闭任务面板$'
    }
    if ($Stage -eq 'pages') {
        Invoke-TrialAction '^日历$'
        $null = Find-TrialControl "^$Today 日视图"
        Save-TrialView 'calendar'
        Invoke-TrialAction "^查看 $Today 截止"
        $null = Find-TrialControl '^退回待办$'
        Invoke-TrialAction '^关闭任务面板$'
        Invoke-TrialAction "^$Today 日视图"
        $null = Find-TrialControl '^另外有'
        Save-TrialView 'day'
        Invoke-TrialAction '^项目$'
        Save-TrialView 'project'
        Invoke-TrialAction '^雾港来信$'
        Save-TrialView 'project-detail'
        Invoke-TrialAction '^视觉风格 · 光谱'
        Save-TrialView 'press-project'
        Invoke-TrialAction '^视觉风格 · 铅印'
        Invoke-TrialAction '^看板$'
        Save-TrialView 'board'
        Invoke-TrialAction '^灵感池'
        Save-TrialView 'pool'
        Invoke-TrialAction '^报告$'
        Save-TrialView 'report'
        Invoke-TrialAction '^查看完成任务$'
        $null = Find-TrialControl '剪辑码头的清晨环境音'
        Save-TrialView 'report-source'
        Invoke-TrialAction '^关闭任务面板$'
        Invoke-TrialAction '^设置$'
        Save-TrialView 'settings'
        $null = [TrialWindow]::ShowWindowAsync($handle,6)
        Start-Sleep -Milliseconds 750
        if (-not [TrialWindow]::IsWindowVisible($handle) -or -not [TrialWindow]::IsIconic($handle)) { throw '设置页最小化后未留在任务栏' }
        $null = [TrialWindow]::ShowWindowAsync($handle,9)
        Start-Sleep -Milliseconds 550
        Invoke-TrialAction '^Skill 审校$'
        $null = Find-TrialControl '^生成工具说明提案$'
        Save-TrialView 'skill'
        Invoke-TrialAction '^数据与备份$'
        Save-TrialView 'backup'
        Invoke-TrialAction '^添加示例$'
        $null = Find-TrialControl '^确认添加$'
        Invoke-TrialAction '^取消$'
        Invoke-TrialAction '^历史核对$'
        $null = Find-TrialControl '^重新检查$'
        Save-TrialView 'migration'
        Invoke-TrialAction '^常用$'
        Invoke-TrialAction '^插件$'
        Save-TrialView 'plugin'
        Invoke-TrialAction '^Hello World'
        Save-TrialView 'plugin-example'
        Invoke-TrialAction '^插件$'
        $null = Find-TrialControl '^Hello World'
    }
    if ($Stage -eq 'decide') {
        Invoke-TrialAction '^待决定'
        $null = Find-TrialControl '^新建待决定$'
        Invoke-TrialAction '回港后要展示航线吗'
        $null = Find-TrialControl '直接展示地图能看出送信的路程' 'Text'
        Save-TrialView 'decisions'
        Invoke-TrialAction '^做出决定$'
        Set-TrialInput '你的结论' '回港时只展示邮戳，保留安静的结尾。' 'Edit'
        Invoke-TrialAction '接下来做什么' 'ComboBox'
        Invoke-TrialAction '^生成未排期任务$' 'ListItem'
        Set-TrialInput '下一步行动' '制作回港邮戳动效' 'Edit'
        Save-TrialView 'record-and-create'
        Invoke-TrialAction '^记录并生成未排期任务$'
        $null = Find-TrialControl '^已决定\s*1$'
        Invoke-TrialAction '^已决定'
        $null = Find-TrialControl '回港时只展示邮戳' 'Text'
        $null = Find-TrialControl '^查看记录$'
        Save-TrialView 'decided'
    }
    if ($Stage -eq 'record-only') {
        # 离开再返回，验证导航重置状态且只剩另一项目的问题。
        Invoke-TrialAction '^全景$'
        Invoke-TrialAction '^待决定'
        Invoke-TrialAction '镜片旋转需要吸附吗'
        $null = Find-TrialControl '手柄微调比较费力' 'Text'
        Invoke-TrialAction '^做出决定$'
        Set-TrialInput '你的结论' '保留手动微调，暂不增加吸附。' 'Edit'
        $null = Find-TrialControl '接下来做什么' 'ComboBox'
        $null = Find-TrialControl '^仅记录结论$'
        Save-TrialView 'record-only'
        Invoke-TrialAction '^仅记录结论$'
        $null = Find-TrialControl '^已决定\s*2$'
        Invoke-TrialAction '^已决定'
        Invoke-TrialAction '镜片旋转需要吸附吗'
        $null = Find-TrialControl '保留手动微调' 'Text'
        Save-TrialView 'decision-history'
    }
    if ($Stage -eq 'draft') {
        Invoke-TrialAction '^全景$'
        Invoke-TrialAction '^打磨渡船靠岸手感'
        Invoke-TrialAction '^编辑$'
        Set-TrialInput '任务标题' '保留本地试航草稿' 'Edit'
    }
    if ($Stage -eq 'conflict') {
        Start-Sleep -Milliseconds 2600
        $title = Find-TrialControl '任务标题' 'Edit'
        if ($title.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -ne '保留本地试航草稿') { throw '同步后编辑内容丢失' }
        Invoke-TrialAction '^保存修改$'
        $null = Find-TrialControl '此任务已在其他窗口修改' 'Text'
        Save-TrialView 'conflict'
        $option=Find-TrialControl '采用最新' 'RadioButton'
        $option.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        Invoke-TrialAction '^确认并保存$'
        $null = Find-TrialControl '^编辑$'
        Invoke-TrialAction '^关闭任务面板$'
        $null = Find-TrialControl '^补充靠岸手柄反馈'
        Invoke-TrialAction '^补充靠岸手柄反馈'
        Invoke-TrialAction '^编辑$'
        Set-TrialInput '任务标题' '复测靠岸手柄反馈' 'Edit'
        Invoke-TrialAction '^保存修改$'
        $null = Find-TrialControl '^编辑$'
        Invoke-TrialAction '^关闭任务面板$'
        $null = Find-TrialControl '^复测靠岸手柄反馈'
    }
} catch {
    try { Save-TrialView 'failure' } catch {}
    throw
}
