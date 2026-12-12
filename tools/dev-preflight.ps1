#Requires -Version 7.0
<#
.SYNOPSIS
  重负载开发任务开始前的本机资源检查（AGENTS.md §16）。

.DESCRIPTION
  重负载任务指：cargo build / check / clippy / test（含 --fix）、cargo update、tauri dev / build、
  npm ci / install、Vitest 全量、E2E 与截图走查、性能套件、生成大样例数据。

  检查项：
    1. 仓库所在盘、Cargo target 所在盘、系统临时目录所在盘的剩余空间；
    2. Cargo target 目录体积；
    3. 可用物理内存；
    4. 是否已有本仓库的构建或测试进程在运行（rust-analyzer 拉起的进程只给提示）。

  任一硬性检查失败时以退出码 1 结束。调用方必须先处理问题（清理本项目构建产物、等待或停止自己启动的任务），
  不得调低阈值或跳过本检查。

.EXAMPLE
  pwsh -NoProfile -File tools/dev-preflight.ps1
#>
[CmdletBinding()]
param(
    [double]$MinFreeGB = 40,
    [double]$MinFreePercent = 10,
    [double]$MaxCargoTargetGB = 40,
    [double]$MinAvailableMemoryGB = 4
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriDir = Join-Path $repoRoot 'tablesmith/src-tauri'
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $tauriDir 'target' }
$tempDir = [System.IO.Path]::GetTempPath()

$failures = [System.Collections.Generic.List[string]]::new()
$warnings = [System.Collections.Generic.List[string]]::new()

function Get-DirectorySizeBytes([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return [int64]0 }
    $options = [System.IO.EnumerationOptions]::new()
    $options.RecurseSubdirectories = $true
    $options.IgnoreInaccessible = $true
    $options.AttributesToSkip = [System.IO.FileAttributes]::ReparsePoint
    [int64]$total = 0
    foreach ($file in [System.IO.Directory]::EnumerateFiles($path, '*', $options)) {
        try { $total += ([System.IO.FileInfo]::new($file)).Length } catch { }
    }
    return $total
}

# 1. 磁盘剩余空间（同一盘只检查一次）
$checkedRoots = @{}
foreach ($entry in @(
        @{ Label = '仓库'; Path = $repoRoot },
        @{ Label = 'Cargo target'; Path = $targetDir },
        @{ Label = '系统临时目录'; Path = $tempDir })) {
    $root = [System.IO.Path]::GetPathRoot([System.IO.Path]::GetFullPath($entry.Path))
    if ($checkedRoots.ContainsKey($root)) { $checkedRoots[$root] += "、$($entry.Label)"; continue }
    $checkedRoots[$root] = $entry.Label
}
foreach ($root in $checkedRoots.Keys) {
    $drive = [System.IO.DriveInfo]::new($root)
    $freeGB = $drive.AvailableFreeSpace / 1GB
    $totalGB = $drive.TotalSize / 1GB
    $freePercent = if ($totalGB -gt 0) { $freeGB / $totalGB * 100 } else { 0 }
    $requiredGB = [math]::Max($MinFreeGB, $totalGB * $MinFreePercent / 100)
    $line = '{0}（{1}）剩余 {2:N1} GB / 共 {3:N1} GB（{4:N1}%），要求 ≥ {5:N1} GB' -f $root, $checkedRoots[$root], $freeGB, $totalGB, $freePercent, $requiredGB
    if ($freeGB -lt $requiredGB) { $failures.Add("磁盘空间不足：$line") } else { Write-Host "[通过] $line" }
}

# 2. Cargo target 体积
$targetGB = (Get-DirectorySizeBytes $targetDir) / 1GB
$targetLine = 'Cargo target {0} 体积 {1:N1} GB，上限 {2:N1} GB' -f $targetDir, $targetGB, $MaxCargoTargetGB
if ($targetGB -gt $MaxCargoTargetGB) {
    $failures.Add("构建产物超限：$targetLine。先在 tablesmith/src-tauri 执行 cargo clean（只清本项目产物）。")
} else {
    Write-Host "[通过] $targetLine"
}

# 3. 可用物理内存
$os = Get-CimInstance Win32_OperatingSystem
$availGB = $os.FreePhysicalMemory * 1KB / 1GB
$totalMemGB = $os.TotalVisibleMemorySize * 1KB / 1GB
$memLine = '可用物理内存 {0:N1} GB / 共 {1:N1} GB，要求 ≥ {2:N1} GB' -f $availGB, $totalMemGB, $MinAvailableMemoryGB
if ($availGB -lt $MinAvailableMemoryGB) { $failures.Add("内存不足：$memLine") } else { Write-Host "[通过] $memLine" }

# 4. 正在运行的重负载进程
$heavyNames = @('cargo', 'rustc', 'cl', 'link', 'cmake', 'tablesmith', 'node')
$all = Get-CimInstance Win32_Process
$byId = @{}
foreach ($p in $all) { $byId[[int]$p.ProcessId] = $p }

function Test-SpawnedByRustAnalyzer($proc) {
    $current = $proc
    for ($i = 0; $i -lt 6 -and $null -ne $current; $i++) {
        if ($current.Name -like 'rust-analyzer*') { return $true }
        $current = $byId[[int]$current.ParentProcessId]
    }
    return $false
}

$repoPattern = [regex]::Escape((Split-Path -Leaf $repoRoot))
foreach ($p in $all) {
    $base = [System.IO.Path]::GetFileNameWithoutExtension($p.Name)
    if ($heavyNames -notcontains $base) { continue }
    $cmd = [string]$p.CommandLine
    if ($base -eq 'node' -and $cmd -notmatch '(tauri|vite|vitest|verify-|puppeteer)') { continue }
    $desc = 'PID {0} {1} {2}' -f $p.ProcessId, $p.Name, ($cmd.Length -gt 160 ? $cmd.Substring(0, 160) + '…' : $cmd)
    if (Test-SpawnedByRustAnalyzer $p) {
        $warnings.Add("IDE（rust-analyzer）进程，会与构建争用 target 目录和 CPU：$desc")
    } elseif ($base -ne 'node' -or $cmd -match $repoPattern) {
        # cargo / rustc / cl / link / cmake 无法可靠判断工作目录，一律视为正在构建：同一时刻只允许一个重负载任务。
        $failures.Add("已有构建或测试进程在运行，必须等它结束或按 PID 停止自己启动的任务后再开始：$desc")
    } else {
        $warnings.Add("其他 Node 重负载进程：$desc")
    }
}

$jobs = [math]::Max(2, [math]::Floor([Environment]::ProcessorCount / 2))
Write-Host ''
Write-Host "本机逻辑核 $([Environment]::ProcessorCount)。本轮重负载命令前设置：`$env:CARGO_BUILD_JOBS = $jobs"

foreach ($w in $warnings) { Write-Host "[提示] $w" -ForegroundColor Yellow }
if ($failures.Count -gt 0) {
    foreach ($f in $failures) { Write-Host "[失败] $f" -ForegroundColor Red }
    Write-Host '预检未通过：不得开始重负载任务，不得调低阈值绕过。' -ForegroundColor Red
    exit 1
}
Write-Host '预检通过。' -ForegroundColor Green
exit 0
