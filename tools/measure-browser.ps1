# Measures the real memory footprint of the tabbed Feather Lite browser
# (FeatherLite.exe plus every msedgewebview2.exe process it spawns).
#
# Each page is opened in a fresh process so pages do not share warm caches.
# Working set includes shared pages and WebView2 runs several processes
# (browser, renderer, GPU, network, utility, crashpad), so the total is the
# honest sum of the whole tree - it is the price of embedding Chromium.
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\FeatherLite.exe"),
    [string]$OutFile = "",
    [string[]]$Pages = @(
        "https://www.google.com/",
        "https://example.com/",
        "https://en.wikipedia.org/wiki/Web_browser",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
    ),
    [int]$SettleSeconds = 10,
    [int]$SampleCount = 3
)

$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$lines = New-Object System.Collections.Generic.List[string]
function Say([string]$text) {
    Write-Output $text
    $lines.Add($text) | Out-Null
}

function Get-TreePids([int]$rootPid, [string]$userDataDir) {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CommandLine)
    $set = @{}
    $set[$rootPid] = $true
    if ($userDataDir) {
        foreach ($p in $all) {
            if ($p.CommandLine -and $p.CommandLine.IndexOf($userDataDir, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                $set[[int]$p.ProcessId] = $true
            }
        }
    }
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($p in $all) {
            $ppid = [int]$p.ParentProcessId
            $procId = [int]$p.ProcessId
            if ($set.ContainsKey($ppid) -and -not $set.ContainsKey($procId)) {
                $set[$procId] = $true
                $changed = $true
            }
        }
    }
    return @($set.Keys | Where-Object { $_ -ne $PID })
}

function Get-TreeStats([int[]]$pids) {
    $procs = @(Get-Process -Id $pids -ErrorAction SilentlyContinue)
    $ws = 0L; $priv = 0L; $cpu = 0.0; $webview = 0; $shell = 0
    foreach ($p in $procs) {
        $ws += $p.WorkingSet64
        $priv += $p.PrivateMemorySize64
        try { $cpu += $p.TotalProcessorTime.TotalSeconds } catch {}
        if ($p.ProcessName -eq 'msedgewebview2') { $webview++ } elseif ($p.ProcessName -eq 'FeatherLite') { $shell++ }
    }
    return [pscustomobject]@{
        Count = $procs.Count
        ShellCount = $shell
        WebViewCount = $webview
        WorkingSetMB = [math]::Round($ws / 1MB, 2)
        PrivateMB = [math]::Round($priv / 1MB, 2)
        CpuSeconds = $cpu
    }
}

function Get-CpuPercent([int[]]$pids, [int]$seconds) {
    $a = Get-TreeStats $pids
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Milliseconds ($seconds * 1000)
    $b = Get-TreeStats $pids
    $elapsed = $sw.Elapsed.TotalSeconds
    $delta = [math]::Max(0.0, $b.CpuSeconds - $a.CpuSeconds)
    return [math]::Round($delta / $elapsed * 100.0, 2)
}

$userDataDir = Join-Path $env:LOCALAPPDATA "FeatherLite\WebView2"
$exeDir = Split-Path -Parent $Exe

Say ("Feather Lite browser memory measurement  " + (Get-Date -Format "yyyy-MM-dd HH:mm:ss"))
Say ("exe: " + $Exe + "  (" + (Get-Item -LiteralPath $Exe).Length + " bytes)")
Say ("WebView2 user data: " + $userDataDir)
Say ("method: fresh FeatherLite.exe per page, settle " + $SettleSeconds + " s, tree = FeatherLite.exe + all msedgewebview2.exe using the Feather Lite profile; " + $SampleCount + " samples after settle")
Say ""

foreach ($page in $Pages) {
    $existing = @(Get-Process FeatherLite -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe })
    if ($existing.Count -gt 0) { throw "FeatherLite is already running from $Exe; close it first." }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $Exe -WorkingDirectory $exeDir -ArgumentList "`"$page`"" -PassThru
    $hwnd = [IntPtr]::Zero
    $title = ""
    while ($sw.ElapsedMilliseconds -lt 30000) {
        $proc.Refresh()
        if ($proc.HasExited) { throw "FeatherLite exited early while opening $page" }
        $h = $proc.MainWindowHandle
        $t = $proc.MainWindowTitle
        if ($h -ne [IntPtr]::Zero -and $t -and $t -notlike "*.exe") { $hwnd = $h; $title = $t; break }
        Start-Sleep -Milliseconds 25
    }
    $windowMs = $sw.ElapsedMilliseconds
    if ($hwnd -eq [IntPtr]::Zero) { throw "FeatherLite window did not appear for $page" }

    # Wait for the title to stop changing, then let WebView2 settle.
    $stable = 0
    $last = $title
    $loadDeadline = $sw.ElapsedMilliseconds + 40000
    while ($sw.ElapsedMilliseconds -lt $loadDeadline -and $stable -lt 12) {
        Start-Sleep -Milliseconds 100
        $proc.Refresh()
        if ($proc.MainWindowTitle -ne $last) { $last = $proc.MainWindowTitle; $stable = 0 } else { $stable++ }
    }
    $loadedMs = $sw.ElapsedMilliseconds
    Start-Sleep -Seconds $SettleSeconds

    $pids = @(Get-TreePids $proc.Id $userDataDir)
    if ($pids.Count -eq 0) {
        # The first CIM query can race process start on a cold WebView2 launch.
        Start-Sleep -Milliseconds 400
        $pids = @(Get-TreePids $proc.Id $userDataDir)
    }
    if ($pids.Count -eq 0) { Say ("  WARNING: no processes found for pid " + $proc.Id) }
    $samples = @()
    for ($i = 0; $i -lt $SampleCount; $i++) {
        $samples += Get-TreeStats $pids
        if ($i -lt $SampleCount - 1) { Start-Sleep -Milliseconds 1500 }
    }
    $wsList = @($samples | ForEach-Object { $_.WorkingSetMB })
    $privList = @($samples | ForEach-Object { $_.PrivateMB })
    $wsAvg = [math]::Round(($wsList | Measure-Object -Average).Average, 2)
    $privAvg = [math]::Round(($privList | Measure-Object -Average).Average, 2)
    $cpu = Get-CpuPercent $pids 3

    Say ("PAGE " + $page)
    Say ("  title: " + $last)
    Say ("  window in " + $windowMs + " ms, title stable at " + $loadedMs + " ms (+" + $SettleSeconds + " s settle)")
    Say ("  processes: " + $samples[0].ShellCount + " FeatherLite shell + " + $samples[0].WebViewCount + " msedgewebview2 (total " + $samples[0].Count + ")")
    Say ("  working set MB samples: " + ($wsList -join ", ") + "  avg " + $wsAvg)
    Say ("  private MB samples:     " + ($privList -join ", ") + "  avg " + $privAvg)
    Say ("  idle CPU (3 s): " + $cpu + " %  of one core")
    Say ""

    # Close the window and wait for the whole process tree to exit.
    $proc.CloseMainWindow() | Out-Null
    $exited = $proc.WaitForExit(10000)
    if (-not $exited) {
        foreach ($id in (Get-TreePids $proc.Id $userDataDir)) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
        Say "  (had to force-close the browser)"
    } else {
        $proc.Refresh()
        Say ("  closed cleanly, exit code " + $proc.ExitCode)
    }
    Start-Sleep -Milliseconds 1500
    $left = @(Get-CimInstance Win32_Process -Property ProcessId, CommandLine | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($userDataDir, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
    Say ("  WebView2 processes left after close: " + $left.Count)
    Say ""
}

if ($OutFile) {
    $dir = Split-Path -Parent $OutFile
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force $dir | Out-Null }
    Set-Content -LiteralPath $OutFile -Value $lines -Encoding UTF8
    Write-Output ("saved " + $OutFile)
}

