# Measures real memory, CPU and startup numbers for Feather Lite and, optionally,
# Chrome and Brave opened with throwaway profiles on the same pages.
#
# Only the processes started by this script are ever stopped. Clean up by
# running with -SkipBrowsers when you only want Feather Lite numbers.
param(
    [Parameter(Mandatory = $true)][string]$FeatherExe,
    [string]$OutFile = "",
    [string[]]$Pages = @(
        "home",
        "https://example.com/",
        "https://en.wikipedia.org/wiki/Web_browser"
    ),
    [switch]$SkipBrowsers,
    [int]$BrowserSettleSeconds = 12,
    [int]$FeatherSettleSeconds = 3
)

$ErrorActionPreference = 'Stop'

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MeasureNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
"@

$lines = New-Object System.Collections.Generic.List[string]
function Say([string]$text) {
    Write-Output $text
    $lines.Add($text) | Out-Null
}

function Get-DescendantPids([int]$rootPid, [string]$marker) {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, CommandLine)
    $set = @{}
    $set[$rootPid] = $true
    if ($marker) {
        foreach ($p in $all) {
            if ($p.CommandLine -and $p.CommandLine.IndexOf($marker, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                $set[[int]$p.ProcessId] = $true
            }
        }
    }
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($p in $all) {
            $ppid = [int]$p.ParentProcessId
            $pid2 = [int]$p.ProcessId
            if ($set.ContainsKey($ppid) -and -not $set.ContainsKey($pid2)) {
                $set[$pid2] = $true
                $changed = $true
            }
        }
    }
    return @($set.Keys | Where-Object { $_ -ne $PID })
}

function Get-TreeStats([int[]]$pids) {
    $procs = @(Get-Process -Id $pids -ErrorAction SilentlyContinue)
    $ws = 0L; $priv = 0L; $cpu = 0.0
    foreach ($p in $procs) {
        $ws += $p.WorkingSet64
        $priv += $p.PrivateMemorySize64
        try { $cpu += $p.TotalProcessorTime.TotalSeconds } catch {}
    }
    return [pscustomobject]@{ Count = $procs.Count; WorkingSetMB = [math]::Round($ws / 1MB, 2); PrivateMB = [math]::Round($priv / 1MB, 2); CpuSeconds = $cpu }
}

function Measure-CpuPercent([int[]]$pids, [int]$seconds) {
    $a = Get-TreeStats $pids
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Milliseconds ($seconds * 1000)
    $b = Get-TreeStats $pids
    $elapsed = $sw.Elapsed.TotalSeconds
    $delta = [math]::Max(0.0, $b.CpuSeconds - $a.CpuSeconds)
    return [math]::Round($delta / $elapsed * 100.0, 2)
}

function Stop-Tree([int[]]$pids, [int]$rootPid) {
    foreach ($id in $pids) {
        if ($id -eq $rootPid) { continue }
        Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
    }
    Stop-Process -Id $rootPid -Force -ErrorAction SilentlyContinue
}

function Remove-ProfileDir([string]$dir) {
    for ($i = 0; $i -lt 10; $i++) {
        if (-not (Test-Path $dir)) { return }
        try {
            Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop
            return
        } catch {
            Start-Sleep -Milliseconds 400
        }
    }
    Say "  (could not fully remove temp profile $dir)"
}

function Measure-Feather([string]$url, [string]$label) {
    $argLine = ""
    if ($url -ne "home") { $argLine = "`"$url`"" }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    if ($argLine) { $proc = Start-Process -FilePath $FeatherExe -ArgumentList $argLine -PassThru }
    else { $proc = Start-Process -FilePath $FeatherExe -PassThru }
    $hwnd = [IntPtr]::Zero
    $title = ""
    while ($sw.ElapsedMilliseconds -lt 30000) {
        $proc.Refresh()
        if ($proc.HasExited) { throw "Feather Lite exited early while opening $label" }
        $h = $proc.MainWindowHandle
        $t = $proc.MainWindowTitle
        if ($h -ne [IntPtr]::Zero -and $t -and $t -notlike "*.exe") { $hwnd = $h; $title = $t; break }
        Start-Sleep -Milliseconds 15
    }
    $windowMs = $sw.ElapsedMilliseconds
    if ($hwnd -eq [IntPtr]::Zero) { throw "Feather Lite window did not appear for $label" }
    # Wait until the title stops changing (page load finished for URL arguments).
    $stable = 0
    $last = $title
    while ($sw.ElapsedMilliseconds -lt 40000 -and $stable -lt 12) {
        Start-Sleep -Milliseconds 100
        $proc.Refresh()
        if ($proc.MainWindowTitle -ne $last) { $last = $proc.MainWindowTitle; $stable = 0 } else { $stable++ }
    }
    $loadedMs = $sw.ElapsedMilliseconds
    Start-Sleep -Seconds $FeatherSettleSeconds
    $proc.Refresh()
    $rect = New-Object MeasureNative+RECT
    [MeasureNative]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
    $samples = @()
    for ($i = 0; $i -lt 3; $i++) {
        $proc.Refresh()
        $samples += [pscustomobject]@{ WS = [math]::Round($proc.WorkingSet64 / 1MB, 2); Priv = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2) }
        Start-Sleep -Milliseconds 700
    }
    $cpuIdle = Measure-CpuPercent @($proc.Id) 3
    $wsText = ($samples | ForEach-Object { $_.WS }) -join " / "
    $privText = ($samples | ForEach-Object { $_.Priv }) -join " / "
    Say ("Feather Lite | {0} | window {1} ms, settled {2} ms | title: {3} | WorkingSet {4} MB | Private {5} MB | idle CPU {6}% of one core | window {7}x{8}" -f $label, $windowMs, $loadedMs, $proc.MainWindowTitle, $wsText, $privText, $cpuIdle, ($rect.Right - $rect.Left), ($rect.Bottom - $rect.Top))
    [MeasureNative]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    if (-not $proc.WaitForExit(6000)) {
        Say "  warning: Feather Lite did not exit after WM_CLOSE; forcing stop"
        $proc | Stop-Process -Force
    }
}

function Measure-Browser([string]$name, [string]$browserExe, [string]$url, [string]$label, [string[]]$extraArgs) {
    if (-not (Test-Path $browserExe)) { Say "$name | $label | not installed at $browserExe"; return }
    $profile = Join-Path $env:TEMP ("feather-measure-" + $name.ToLower() + "-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
    New-Item -ItemType Directory -Force $profile | Out-Null
    $target = $url
    if ($url -eq "home") { $target = "about:blank" }
    $args = @("--user-data-dir=$profile", "--no-first-run", "--no-default-browser-check", "--disable-background-networking", "--disable-component-update", "--disable-sync", "--disable-extensions", "--new-window") + $extraArgs + @($target)
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $browserExe -ArgumentList $args -PassThru
    # Wait for any visible window belonging to the tree (the launched stub may hand off).
    $hwnd = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt 45000) {
        $pids = Get-DescendantPids $proc.Id $profile
        foreach ($id in $pids) {
            $p = Get-Process -Id $id -ErrorAction SilentlyContinue
            if ($p -and $p.MainWindowHandle -ne [IntPtr]::Zero -and [MeasureNative]::IsWindowVisible($p.MainWindowHandle) -and $p.MainWindowTitle -notlike "*Feather*") {
                $hwnd = $p.MainWindowHandle
                break
            }
        }
        if ($hwnd -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 150
    }
    $windowMs = $sw.ElapsedMilliseconds
    if ($hwnd -eq [IntPtr]::Zero) {
        Say "$name | $label | no window appeared within 45 s"
        $pids = Get-DescendantPids $proc.Id $profile
        Stop-Tree $pids $proc.Id
        Remove-ProfileDir $profile
        return
    }
    # Let the page settle, then sample memory three times.
    Start-Sleep -Seconds $BrowserSettleSeconds
    $wsSamples = @(); $privSamples = @(); $counts = @()
    for ($i = 0; $i -lt 3; $i++) {
        $pids = Get-DescendantPids $proc.Id $profile
        $st = Get-TreeStats $pids
        $wsSamples += $st.WorkingSetMB; $privSamples += $st.PrivateMB; $counts += $st.Count
        if ($i -lt 2) { Start-Sleep -Milliseconds 900 }
    }
    $pids = Get-DescendantPids $proc.Id $profile
    $cpuIdle = Measure-CpuPercent $pids 3
    $finalPids = Get-DescendantPids $proc.Id $profile
    $st = Get-TreeStats $finalPids
    Say ("{0} | {1} | window {2} ms | WorkingSet {3} MB (avg of 3) | Private {4} MB (avg of 3) | idle CPU {5}% of one core | processes {6} (peak {7})" -f $name, $label, $windowMs, [math]::Round(($wsSamples | Measure-Object -Average).Average, 2), [math]::Round(($privSamples | Measure-Object -Average).Average, 2), $cpuIdle, $st.Count, (($counts | Measure-Object -Maximum).Maximum))
    # Close only the tree this script started.
    try { $null = (Get-Process -Id $proc.Id -ErrorAction SilentlyContinue).CloseMainWindow() } catch {}
    $deadline = [System.Diagnostics.Stopwatch]::StartNew()
    while ($deadline.ElapsedMilliseconds -lt 6000) {
        $still = @(Get-Process -Id (Get-DescendantPids $proc.Id $profile) -ErrorAction SilentlyContinue)
        if ($still.Count -eq 0) { break }
        Start-Sleep -Milliseconds 300
    }
    $left = Get-DescendantPids $proc.Id $profile
    if ($left.Count -gt 0) { Stop-Tree $left $proc.Id }
    Start-Sleep -Milliseconds 1200
    Remove-ProfileDir $profile
}

Say ("Machine: {0} logical cores, {1} GB RAM, {2}" -f [Environment]::ProcessorCount, [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1), (Get-Date -Format "yyyy-MM-dd HH:mm"))
Say ("Feather Lite binary: {0} ({1:N0} bytes)" -f $FeatherExe, (Get-Item $FeatherExe).Length)
Say ""
Say "== Feather Lite =="
foreach ($page in $Pages) { Measure-Feather $page $page }

if (-not $SkipBrowsers) {
    $chrome = "C:\Program Files\Google\Chrome\Application\chrome.exe"
    $brave = "C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"
    Say ""
    Say "== Chrome (fresh throwaway profile per page) =="
    foreach ($page in $Pages) { if ($page -ne "home") { Measure-Browser "Chrome" $chrome $page $page @() } }
    Say ""
    Say "== Brave (fresh throwaway profile per page) =="
    foreach ($page in $Pages) { if ($page -ne "home") { Measure-Browser "Brave" $brave $page $page @() } }
}

if ($OutFile) {
    $dir = Split-Path -Parent $OutFile
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force $dir | Out-Null }
    [IO.File]::WriteAllLines($OutFile, $lines)
    Write-Output "saved=$OutFile"
}
