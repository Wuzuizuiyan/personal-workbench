# Reviewed package entries are also checked against the Git staging list.
param(
  [Parameter(Mandatory)][ValidateSet('workflow','library','retrospective','plugin-author-kit')][string]$Package,
  [Parameter(Mandatory)][string]$Root,
  [Parameter(Mandatory)][string]$Archive,
  [Parameter(Mandatory)][string]$Entries
)
$ErrorActionPreference = 'Stop'
$library = @('manifest.json','README.md','entry.mjs','guide.md','index.html')
$files = @(switch ($Package) {
  'workflow' {
    @(
      'manifest.json','README.md','cli.mjs','stdio.mjs',
      'entry.mjs','options.mjs','record.mjs','rules.mjs','context.mjs',
      'workflow.mjs','view.mjs','decisions.mjs','decision-followup.mjs','proposal.mjs','runs.mjs',
      'direction.mjs','agreement.mjs','collaboration.mjs','methods.mjs','method-panel.mjs',
      'steps.mjs','program.mjs','transitions.mjs','instances.mjs','launcher.mjs',
      'assessment.mjs','quality.mjs','audit.mjs','index.html','flows.json','工作台协作.md','组合执行.md'
    ) | ForEach-Object { 'workflow/' + $_ }
  }
  'library' { $library | ForEach-Object { 'library/' + $_ } }
  'retrospective' {
    @(
      'manifest.json','README.md','entry.mjs','evidence.mjs','review.mjs',
      'view.mjs','changes.mjs','skill.mjs','effects.mjs','scope.mjs','outcomes.mjs','guide.md','index.html'
    ) | ForEach-Object { 'retrospective/' + $_ }
  }
  'plugin-author-kit' {
    'README.md'
    'app/docs/reference/plugin-extensions.md'
    'app/docs/reference/mcp-api.md'
    $library | ForEach-Object { 'plugins/library/' + $_ }
  }
})
$approved = @(ConvertFrom-Json -InputObject $Entries)
if ($files.Count -ne $approved.Count) { throw '发行内容与审核清单数量不符' }
for ($i = 0; $i -lt $files.Count; $i++) {
  if ($files[$i] -cne $approved[$i]) { throw "发行内容与审核清单不符 $($files[$i])" }
}
$utf8 = [Text.Encoding]::UTF8
$mode = [IO.Compression.ZipArchiveMode]::Create
$zip = [IO.Compression.ZipFile]::Open($Archive, $mode, $utf8)
try {
  foreach ($name in $files) {
    $source = Join-Path $Root $name
    $entry = $zip.CreateEntry($name, [IO.Compression.CompressionLevel]::Optimal)
    $entry.LastWriteTime = [DateTimeOffset]::new(2000,1,1,0,0,0,[TimeSpan]::Zero)
    $stream = $entry.Open()
    try {
      $bytes = [IO.File]::ReadAllBytes($source)
      $stream.Write($bytes,0,$bytes.Length)
    } finally { $stream.Dispose() }
  }
} finally { $zip.Dispose() }
$read = [IO.Compression.ZipFile]::OpenRead($Archive)
try {
  if ($read.Entries.Count -ne $files.Count) { throw '发行文件数量不符' }
  foreach ($name in $files) {
    $entry = $read.GetEntry($name)
    if ($null -eq $entry) { throw "缺少 $name" }
    $stream = $entry.Open()
    $actual = [IO.MemoryStream]::new()
    try {
      $stream.CopyTo($actual)
      $expected = [IO.File]::ReadAllBytes((Join-Path $Root $name))
      if (-not [Collections.StructuralComparisons]::StructuralEqualityComparer.Equals($expected,$actual.ToArray())) {
        throw "文件校验失败 $name"
      }
    } finally { $actual.Dispose(); $stream.Dispose() }
  }
} finally { $read.Dispose() }
