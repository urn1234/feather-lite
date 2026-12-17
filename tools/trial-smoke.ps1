# End-to-end test for the 15-day trial in FeatherLite.exe.
#
# Seeds real DPAPI-protected trial states on this machine, launches the real
# release build, checks the UI and persisted state, then restores the previous
# trial state (or removes the test state if there was none). Needs an
# interactive desktop session because it reads/closes real windows and dialogs.
#
# The exe must have WebView2Loader.dll next to it. Example:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\trial-smoke.ps1 `
#     -Exe target\release\FeatherLite.exe
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\FeatherLite.exe"),
    [string]$OutDir = "",
    [int]$LaunchTimeoutMs = 25000
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class FeatherTrialUi {
    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, StringBuilder lParam);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc cb, IntPtr lParam);

    public static string Text(IntPtr h) {
        var sb = new StringBuilder(4096);
        SendMessage(h, 0x000D, (IntPtr)4096, sb);
        return sb.ToString();
    }
    public static List<IntPtr> WindowsOf(uint pid, string titlePart, bool visibleOnly) {
        var list = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            if (visibleOnly && !IsWindowVisible(h)) return true;
            string t = Text(h);
            if (titlePart == null || t.IndexOf(titlePart, StringComparison.OrdinalIgnoreCase) >= 0) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }
    public static string Class(IntPtr h) {
        var sb = new StringBuilder(256);
        GetClassName(h, sb, sb.Capacity);
        return sb.ToString();
    }
    public static bool ClickDefaultButton(IntPtr dlg) {
        IntPtr button = IntPtr.Zero;
        EnumChildWindows(dlg, (h, l) => {
            if (Class(h) == "Button") { button = h; return false; }
            return true;
        }, IntPtr.Zero);
        if (button == IntPtr.Zero) return false;
        PostMessage(button, 0x00F5, IntPtr.Zero, IntPtr.Zero); // BM_CLICK
        return true;
    }
    public static string DialogText(IntPtr dlg) {
        var parts = new List<string>();
        EnumChildWindows(dlg, (h, l) => {
            string t = Text(h);
            if (!string.IsNullOrWhiteSpace(t)) parts.Add(t);
            return true;
        }, IntPtr.Zero);
        return string.Join("\n", parts);
    }
}
"@

$Exe = (Resolve-Path -LiteralPath $Exe).Path
$ExeDir = Split-Path -Parent $Exe
if (-not (Test-Path (Join-Path $ExeDir "WebView2Loader.dll"))) {
    throw "WebView2Loader.dll must be next to $Exe"
}

$localDir = Join-Path $env:LOCALAPPDATA "FeatherLite"
$roamingDir = Join-Path $env:APPDATA "FeatherLite"
$fileLocal = Join-Path $localDir "trial.dat"
$fileRoaming = Join-Path $roamingDir "trial.dat"
$fileProfile = Join-Path $localDir "WebView2\.fltrial"
$copyPaths = @($fileLocal, $fileRoaming, $fileProfile)
$copyNames = @("registry", "local", "roaming", "profile")
$regParent = "HKCU:\Software\FeatherLite"
$regPath = "HKCU:\Software\FeatherLite\Trial"
$entropy = [Text.Encoding]::UTF8.GetBytes("FeatherLite.Trial.v1")
$DAY = [uint64]86400
$TRIAL = [uint64](15 * 86400)

$script:failures = New-Object System.Collections.Generic.List[string]
$script:currentProc = $null
$script:copies = New-Object object[] 4

function Check([string]$name, [bool]$ok, [string]$detail = "") {
    if ($ok) { Write-Output "PASS  $name  $detail" }
    else {
        Write-Output "FAIL  $name  $detail"
        $script:failures.Add($name) | Out-Null
    }
}

function NowSec { return [uint64][DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }

function Get-RegBytes {
    try {
        $item = Get-ItemProperty -Path $regPath -Name State -ErrorAction Stop
        return ,([byte[]]$item.State)
    } catch {
        return $null
    }
}

function Set-RegBytes([byte[]]$blob) {
    if (-not (Test-Path $regParent)) { New-Item -Path $regParent -Force | Out-Null }
    if (-not (Test-Path $regPath)) { New-Item -Path $regPath -Force | Out-Null }
    New-ItemProperty -Path $regPath -Name State -PropertyType Binary -Value $blob -Force | Out-Null
}

function Remove-TrialState {
    if (Test-Path $regPath) { Remove-Item -Path $regPath -Recurse -Force }
    foreach ($path in $copyPaths) {
        if (Test-Path $path) { Remove-Item -Path $path -Force }
    }
}

function New-TrialBlob([uint64]$start, [uint64]$lastSeen, [uint64]$used) {
    $bytes = New-Object byte[] 32
    [Text.Encoding]::ASCII.GetBytes("FLTRIAL1").CopyTo($bytes, 0)
    [BitConverter]::GetBytes($start).CopyTo($bytes, 8)
    [BitConverter]::GetBytes($lastSeen).CopyTo($bytes, 16)
    [BitConverter]::GetBytes($used).CopyTo($bytes, 24)
    $protected = [System.Security.Cryptography.ProtectedData]::Protect(
        $bytes, $entropy, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)
    return ,$protected
}

function Read-TrialBlob([byte[]]$blob) {
    $plain = [System.Security.Cryptography.ProtectedData]::Unprotect(
        $blob, $entropy, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)
    if ($plain.Length -ne 32 -or [Text.Encoding]::ASCII.GetString($plain, 0, 8) -ne "FLTRIAL1") {
        throw "not a Feather Lite trial record"
    }
    return [pscustomobject]@{
        Start    = [BitConverter]::ToUInt64($plain, 8)
        LastSeen = [BitConverter]::ToUInt64($plain, 16)
        Used     = [BitConverter]::ToUInt64($plain, 24)
    }
}

function Seed-TrialState([uint64]$start, [uint64]$lastSeen, [uint64]$used) {
    Remove-TrialState
    $blob = [byte[]](New-TrialBlob $start $lastSeen $used)
    Set-RegBytes $blob
    foreach ($path in $copyPaths) {
        New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
        [IO.File]::WriteAllBytes($path, $blob)
    }
}

function Load-StateCopies {
    try { $script:copies[0] = Read-TrialBlob ([byte[]](Get-RegBytes)) } catch { $script:copies[0] = $null }
    for ($i = 0; $i -lt 3; $i++) {
        try { $script:copies[$i + 1] = Read-TrialBlob ([IO.File]::ReadAllBytes($copyPaths[$i])) }
        catch { $script:copies[$i + 1] = $null }
    }
}

function Count-PresentCopies {
    $n = 0
    for ($i = 0; $i -lt 4; $i++) { if ($null -ne $script:copies[$i]) { $n++ } }
    return $n
}

function Start-TrialExe {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.WorkingDirectory = $ExeDir
    $psi.UseShellExecute = $false
    $script:currentProc = [System.Diagnostics.Process]::Start($psi)
    return $script:currentProc
}

function Wait-Window([int]$procId, [string]$titlePart, [int]$timeoutMs) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        $wins = [FeatherTrialUi]::WindowsOf([uint32]$procId, $titlePart, $true)
        if ($wins.Count -gt 0) { return $wins[0] }
        Start-Sleep -Milliseconds 150
    }
    return [IntPtr]::Zero
}

function Save-WindowShot([int]$procId, [string]$name) {
    if (-not $OutDir -or -not $name) { return }
    $outFile = Join-Path $OutDir $name
    try {
        & (Join-Path $PSScriptRoot "capture-window.ps1") -ProcessId $procId -OutFile $outFile -SettleMs 300 | Out-Null
        Write-Output "  saved $outFile"
    } catch {
        Write-Output "  (screenshot skipped: $($_.Exception.Message))"
    }
}

function Invoke-ActiveRun([string]$label, [int]$settleMs = 1500, [string]$shot = "") {
    $proc = Start-TrialExe
    $hwnd = Wait-Window $proc.Id "Feather Lite" $LaunchTimeoutMs
    Check "$label opens the browser window" ($hwnd -ne [IntPtr]::Zero) "pid=$($proc.Id)"
    if ($hwnd -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds $settleMs
        Save-WindowShot $proc.Id $shot
        Check "$label is still running before close" (-not $proc.HasExited) ""
        [FeatherTrialUi]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    }
    if (-not $proc.WaitForExit($LaunchTimeoutMs)) {
        try { $proc.Kill() } catch {}
        Check "$label closes cleanly (exit 0)" $false "timed out waiting for exit"
        return
    }
    Check "$label closes cleanly (exit 0)" ($proc.ExitCode -eq 0) "exit=$($proc.ExitCode)"
}

function Invoke-ExpiredRun([string]$label, [string]$shot = "") {
    $proc = Start-TrialExe
    $dlg = Wait-Window $proc.Id "Trial expired" $LaunchTimeoutMs
    Check "$label shows the trial-expired dialog" ($dlg -ne [IntPtr]::Zero) "pid=$($proc.Id)"
    $text = ""
    if ($dlg -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 250
        $text = [FeatherTrialUi]::DialogText($dlg)
        Save-WindowShot $proc.Id $shot
        Check "$label dialog says the 15-day trial ended" ($text -match "15-day Feather Lite trial has ended") ""
        Check "$label dialog gives the trial start date" ($text -match "Trial started: \d{4}-\d{2}-\d{2}") ""
        Check "$label dialog mentions FeatherReader stays available" ($text -match "FeatherReader\.exe") ""
        $browserWins = [FeatherTrialUi]::WindowsOf([uint32]$proc.Id, "Feather Lite", $true) |
            Where-Object { $_ -ne $dlg }
        Check "$label creates no browser window before exiting" (@($browserWins).Count -eq 0) ""
        $clicked = [FeatherTrialUi]::ClickDefaultButton($dlg)
        Check "$label dialog has an OK button" $clicked ""
    }
    if (-not $proc.WaitForExit(10000)) {
        try { $proc.Kill() } catch {}
        Check "$label exits after OK (exit 0)" $false "timed out after dismissing dialog"
        return
    }
    Check "$label exits after OK (exit 0)" ($proc.ExitCode -eq 0) "exit=$($proc.ExitCode)"
}

$backupDir = Join-Path $env:TEMP ("feather-trial-backup-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $backupDir | Out-Null

# Back up whatever trial state (if any) exists, so running this test on a real
# machine does not consume or reset a real trial.
$existingReg = Get-RegBytes
if ($null -ne $existingReg) { [IO.File]::WriteAllBytes((Join-Path $backupDir "registry.bin"), $existingReg) }
for ($i = 0; $i -lt 3; $i++) {
    if (Test-Path $copyPaths[$i]) {
        Copy-Item -LiteralPath $copyPaths[$i] -Destination (Join-Path $backupDir ("copy" + $i + ".bin")) -Force
    }
}

try {
    # Do not fight an already-running instance of this exact exe.
    Get-Process FeatherLite -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $Exe } |
        ForEach-Object { try { $_.Kill() } catch {} }
    Start-Sleep -Milliseconds 300

    # --- 1. Fresh trial: first run creates all copies with the full 15 days ----
    Remove-TrialState
    $t0 = NowSec
    Invoke-ActiveRun "fresh trial" 2500 "trial-1-fresh.png"
    Load-StateCopies
    $n = Count-PresentCopies
    Check "fresh run writes all 4 protected copies" ($n -eq 4) "present=$n"
    if ($n -eq 4) {
        $c = $script:copies[0]
        Check "fresh trial starts at the current time" ($c.Start -ge ($t0 - 5) -and $c.Start -le (NowSec + 5)) "start=$($c.Start) t0=$t0"
        Check "fresh trial has full 15 days remaining" ($c.Used -lt 180) "used=$($c.Used)s"
        $same = $true
        for ($i = 1; $i -lt 4; $i++) {
            if ($script:copies[$i].Start -ne $c.Start -or $script:copies[$i].Used -ne $c.Used -or $script:copies[$i].LastSeen -ne $c.LastSeen) { $same = $false }
        }
        Check "all four copies hold the same record" $same ""
    }

    # --- 2. Near-expiry trial (2 hours left) still opens normally ---------------
    $now = NowSec
    $nearUsed = $TRIAL - 7200
    Seed-TrialState ($now - $nearUsed) $now $nearUsed
    Invoke-ActiveRun "near-expiry trial (2 hours left)" 2500 "trial-2-hours-left.png"
    Load-StateCopies
    if ($null -ne $script:copies[0]) {
        $c = $script:copies[0]
        Check "near-expiry run keeps the original start" ($c.Start -eq ($now - $nearUsed)) "start=$($c.Start)"
        Check "near-expiry run keeps counting from the seeded usage" ($c.Used -ge $nearUsed -and $c.Used -le ($nearUsed + 180)) "used=$($c.Used)s expected~$nearUsed"
    } else {
        Check "near-expiry run leaves readable state" $false "no valid copies"
    }

    # --- 3. Clock rollback is charged as used time, not given back -------------
    # Add a one-minute margin so the second between seeding and launch cannot
    # make the rollback land one second short of the expected value.
    $now = NowSec
    $future = $now + 2 * $DAY + 60
    Seed-TrialState ($now - 10 * $DAY) $future (10 * $DAY)
    Invoke-ActiveRun "clock-rollback trial (2 days behind high-water)" 1800 "trial-3-rollback.png"
    Load-StateCopies
    if ($null -ne $script:copies[0]) {
        $c = $script:copies[0]
        Check "2-day rollback adds 2 days to used time" ($c.Used -ge (12 * $DAY) -and $c.Used -le (12 * $DAY + 180)) "used=$($c.Used)s expected~$(12 * $DAY)s"
        Check "rollback keeps the clock high-water mark" ($c.LastSeen -eq $future) "lastSeen=$($c.LastSeen) seeded=$future"
        Check "rollback does not reset the trial start" ($c.Start -eq ($now - 10 * $DAY)) "start=$($c.Start)"
    } else {
        Check "rollback run leaves readable state" $false "no valid copies"
    }

    # --- 4. Rollback that pushes usage past 15 days ends the trial --------------
    # Seeded just over 14 days used, plus a rollback of about 1 day (1 minute
    # margin covers the second between seeding and launch).
    $now = NowSec
    Seed-TrialState ($now - 14 * $DAY - 60) ($now + $DAY) (14 * $DAY + 60)
    Invoke-ExpiredRun "rollback past 15 days" "trial-4-expired-rollback.png"
    Load-StateCopies
    if ($null -ne $script:copies[0]) {
        Check "expired run persists at least 15 days used" ($script:copies[0].Used -ge $TRIAL) "used=$($script:copies[0].Used)s"
        Check "expired run rewrites all 4 copies" ((Count-PresentCopies) -eq 4) ""
    } else {
        Check "expired run leaves readable state" $false "no valid copies"
    }

    # --- 5. Expired state stays expired even when the clock is earlier ----------
    $now = NowSec
    Seed-TrialState ($now - 25 * $DAY) ($now - 10 * $DAY) $TRIAL
    Invoke-ExpiredRun "sticky expired trial" "trial-5-expired-sticky.png"
    Load-StateCopies
    if ($null -ne $script:copies[0]) {
        Check "sticky expiry never drops below 15 days used" ($script:copies[0].Used -ge $TRIAL) "used=$($script:copies[0].Used)s"
    } else {
        Check "sticky expiry leaves readable state" $false "no valid copies"
    }

    # --- 6. Deleting/corrupting some copies does not reset the trial ------------
    $now = NowSec
    $origStart = $now - 9 * $DAY
    Seed-TrialState $origStart $now (9 * $DAY)
    Invoke-ActiveRun "copy-resilience baseline run" 1200 ""
    Load-StateCopies
    $usedBefore = 0
    if ($null -ne $script:copies[0]) { $usedBefore = [uint64]$script:copies[0].Used }
    Check "baseline run persisted around 9 days" ($usedBefore -ge (9 * $DAY) -and $usedBefore -le (9 * $DAY + 180)) "used=$($usedBefore)s"

    # Remove the obvious local file and corrupt the registry copy; the roaming
    # and profile copies must restore everything without resetting the clock.
    if (Test-Path $fileLocal) { Remove-Item -LiteralPath $fileLocal -Force }
    $garbage = New-Object byte[] 37
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    $rng.GetBytes($garbage)
    $rng.Dispose()
    Set-RegBytes $garbage
    Invoke-ActiveRun "run with deleted and corrupt copies" 1200 ""
    Load-StateCopies
    Check "surviving copies recreate all 4 records" ((Count-PresentCopies) -eq 4) ""
    if ($null -ne $script:copies[0]) {
        $c = $script:copies[0]
        Check "deleting a copy does not reset the trial start" ($c.Start -eq $origStart) "start=$($c.Start) expected=$origStart"
        Check "deleting a copy does not reset used time" ($c.Used -ge $usedBefore -and $c.Used -le ($usedBefore + 180)) "used=$($c.Used)s baseline=$usedBefore"
    } else {
        Check "restored state is readable" $false "registry copy invalid"
    }
} finally {
    if ($null -ne $script:currentProc -and -not $script:currentProc.HasExited) {
        try { $script:currentProc.Kill() } catch {}
    }
    # Restore the machine's previous trial state (or leave it absent).
    $backupReg = Join-Path $backupDir "registry.bin"
    if (Test-Path $backupReg) {
        Set-RegBytes ([IO.File]::ReadAllBytes($backupReg))
    } elseif (Test-Path $regPath) {
        Remove-Item -Path $regPath -Recurse -Force
    }
    for ($i = 0; $i -lt 3; $i++) {
        $bak = Join-Path $backupDir ("copy" + $i + ".bin")
        if (Test-Path $bak) {
            New-Item -ItemType Directory -Force (Split-Path -Parent $copyPaths[$i]) | Out-Null
            Copy-Item -LiteralPath $bak -Destination $copyPaths[$i] -Force
        } elseif (Test-Path $copyPaths[$i]) {
            Remove-Item -LiteralPath $copyPaths[$i] -Force
        }
    }
    Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Output ""
if ($script:failures.Count -eq 0) {
    Write-Output "TRIAL SMOKE OK"
    exit 0
} else {
    Write-Output ("TRIAL SMOKE FAILED: " + ($script:failures -join "; "))
    exit 1
}
