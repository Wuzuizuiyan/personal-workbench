# Pack only the reviewed files. Normalize timestamps, then verify every entry.
param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference = 'Stop'
$files = @(
  'manifest.json',
  'entry.mjs',
  'options.mjs',
  'record.mjs',
  'rules.mjs',
  'context.mjs',
  'workflow.mjs',
  'view.mjs',
  'decisions.mjs',
  'proposal.mjs',
  'index.html',
  'flows.json',
  '工作台协作.md',
  'README.md',
  'images/library.png',
  'images/project.png'
)
$utf8 = [Text.Encoding]::UTF8
$mode = [IO.Compression.ZipArchiveMode]::Create
$zip = [IO.Compression.ZipFile]::Open($Archive, $mode, $utf8)
try {
  foreach ($name in $files) {
    $source = Join-Path $Root $name
    $entry = $zip.CreateEntry('workflow/' + $name, [IO.Compression.CompressionLevel]::Optimal)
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
  if ($read.Entries.Count -ne $files.Count) { throw '插件文件数量不符' }
  foreach ($name in $files) {
    $entry = $read.GetEntry('workflow/' + $name)
    if ($null -eq $entry) { throw "缺少 $name" }
    $stream = $entry.Open()
    try {
      $sum = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
      if ($sum -ne (Get-FileHash -LiteralPath (Join-Path $Root $name) -Algorithm SHA256).Hash) { throw "文件校验失败 $name" }
    } finally { $stream.Dispose() }
  }
} finally { $read.Dispose() }
