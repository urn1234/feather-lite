# Real end-to-end smoke test for the tabbed Feather Lite browser.
#
# Drives the actual release window with real keystrokes (SendKeys), so it must
# run in an interactive desktop session. It checks page loads through the
# window title, inspects the address bar EDIT control, verifies YouTube video
# playback through the Chrome DevTools Protocol (optional, needs Python +
# tools\cdp-eval.py), saves window-only screenshots, and checks that the
# process exits cleanly with no leftover msedgewebview2 processes.
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\FeatherLite.exe"),
    [string]$OutDir = (Join-Path $PSScriptRoot "..\screenshots\release"),
    [string]$Python = "python",
    [string]$CdpHelper = (Join-Path $PSScriptRoot "cdp-eval.py"),
    [int]$CdpPort = 9350,
    [switch]$NoCdp
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FeatherBrowserUi {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, StringBuilder lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    public static bool ForceForeground(IntPtr h) {
        IntPtr fg = GetForegroundWindow();
        uint pid;
        uint fgThread = GetWindowThreadProcessId(fg, out pid);
        uint cur = GetCurrentThreadId();
        AttachThreadInput(cur, fgThread, true);
        BringWindowToTop(h);
        bool ok = SetForegroundWindow(h);
        AttachThreadInput(cur, fgThread, false);
        return ok;
    }
}
"@

$Exe = (Resolve-Path -LiteralPath $Exe).Path
$ExeDir = Split-Path -Parent $Exe
if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Force $OutDir | Out-Null }

$failures = New-Object System.Collections.Generic.List[string]
function Check([string]$name, [bool]$ok, [string]$detail = "") {
    if ($ok) { Write-Output "PASS  $name  $detail" }
    else { Write-Output "FAIL  $name  $detail"; $failures.Add($name) | Out-Null }
}

function Get-Text([IntPtr]$hwnd) {
    $sb = New-Object System.Text.StringBuilder 2048
    [FeatherBrowserUi]::SendMessage($hwnd, 0x000D, [IntPtr]2048, $sb) | Out-Null
    return $sb.ToString()
}

function Get-Address([IntPtr]$main) {
    $edit = [FeatherBrowserUi]::FindWindowEx($main, [IntPtr]::Zero, "EDIT", $null)
    if ($edit -eq [IntPtr]::Zero) { return "" }
    return Get-Text $edit
}

function Get-Title([IntPtr]$main) {
    $sb = New-Object System.Text.StringBuilder 1024
    [FeatherBrowserUi]::GetWindowText($main, $sb, 1024) | Out-Null
    return $sb.ToString()
}

function Wait-Title([IntPtr]$main, [string]$pattern, [int]$timeoutMs = 25000) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        $t = Get-Title $main
        if ($t -like $pattern) { return $t }
        Start-Sleep -Milliseconds 100
    }
    throw "Timed out waiting for title '$pattern' (current: '$(Get-Title $main)')"
}

function Activate([IntPtr]$main) {
    for ($attempt = 0; $attempt -lt 15; $attempt++) {
        [FeatherBrowserUi]::ShowWindow($main, 9) | Out-Null
        if ([FeatherBrowserUi]::GetForegroundWindow() -eq $main) { break }
        [FeatherBrowserUi]::ForceForeground($main) | Out-Null
        Start-Sleep -Milliseconds 180
    }
    if ([FeatherBrowserUi]::GetForegroundWindow() -ne $main) { throw "Could not bring the browser window to the foreground" }
    Start-Sleep -Milliseconds 200
}

function Send-Keys([string]$keys, [int]$delayMs = 250) {
    [System.Windows.Forms.SendKeys]::SendWait($keys)
    Start-Sleep -Milliseconds $delayMs
}

function Go-Address([IntPtr]$main, [string]$text, [int]$delayMs = 350) {
    Activate $main
    Send-Keys "^l" 250
    Send-Keys $text 250
    Send-Keys "{ENTER}" $delayMs
}

function Capture-Window([IntPtr]$main, [string]$name) {
    $rect = New-Object FeatherBrowserUi+RECT
    [FeatherBrowserUi]::GetWindowRect($main, [ref]$rect) | Out-Null
    $w = $rect.Right - $rect.Left
    $h = $rect.Bottom - $rect.Top
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size $w, $h))
    $path = Join-Path $OutDir $name
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Write-Output "  saved $path ($w x $h)"
}

function Cdp-Eval([string]$expression) {
    $out = & $Python $CdpHelper $CdpPort eval $expression 2>&1 | Out-String
    return $out.Trim()
}

function Wait-Cdp([int]$timeoutMs = 15000) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        try {
            $resp = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$CdpPort/json" -TimeoutSec 2
            if ($resp.StatusCode -eq 200) { return $true }
        } catch { }
        Start-Sleep -Milliseconds 300
    }
    return $false
}

# Make sure no other FeatherLite is holding the WebView2 profile or the port.
Get-Process FeatherLite -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } | Stop-Process -Force
Start-Sleep -Milliseconds 400

$browserArgs = @("--remote-debugging-port=$CdpPort")
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $Exe -WorkingDirectory $ExeDir -ArgumentList $browserArgs -PassThru
$main = [IntPtr]::Zero
while ($sw.ElapsedMilliseconds -lt 15000) {
    $proc.Refresh()
    if ($proc.HasExited) { throw "FeatherLite exited early with code $($proc.ExitCode)" }
    if ($proc.MainWindowHandle -ne [IntPtr]::Zero) { $main = $proc.MainWindowHandle; break }
    Start-Sleep -Milliseconds 50
}
if ($main -eq [IntPtr]::Zero) { throw "No main window appeared" }
Write-Output "launched pid $($proc.Id), window in $($sw.ElapsedMilliseconds) ms"

# --- 1. Default start page (Google) ------------------------------------------------
$t = Wait-Title $main "*Google*Feather Lite*" 20000
Check "browser opens Google on launch" ($t -like "Google*Feather Lite*") "title='$t' in $($sw.ElapsedMilliseconds) ms"
Check "address bar shows the start URL" ((Get-Address $main) -eq "https://www.google.com/") (Get-Address $main)
Capture-Window $main "browser-home.png"

# --- 2. Navigate to a YouTube watch page by typing --------------------------------
Go-Address $main "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
$t = Wait-Title $main "*YouTube*Feather Lite*" 30000
Check "typing a YouTube URL opens the watch page" ($t -like "*YouTube*Feather Lite*") "title='$t'"
Start-Sleep -Seconds 9
Check "address bar shows the YouTube URL" ((Get-Address $main) -eq "https://www.youtube.com/watch?v=dQw4w9WgXcQ") (Get-Address $main)
if (-not $NoCdp -and (Get-Command $Python -ErrorAction SilentlyContinue) -and (Test-Path $CdpHelper) -and (Wait-Cdp)) {
    $video = $null
    for ($i = 0; $i -lt 20; $i++) {
        $raw = Cdp-Eval "(() => { const v = document.querySelector('video'); return JSON.stringify(v ? {readyState:v.readyState, duration:Math.round(v.duration), paused:v.paused, currentTime:+v.currentTime.toFixed(2), w:v.videoWidth, h:v.videoHeight} : {video:false}); })()"
        try { $video = $raw | ConvertFrom-Json } catch { $video = $null }
        if ($video -and $video.readyState -ge 2 -and $video.duration -gt 0) { break }
        Start-Sleep -Seconds 1
    }
    Check "YouTube video element is playable" ($null -ne $video -and $video.readyState -ge 2 -and $video.duration -gt 0 -and $video.w -gt 0) "readyState=$($video.readyState) duration=$($video.duration) $($video.w)x$($video.h)"
    if ($video -and -not $video.paused) {
        $before = [double]$video.currentTime
        Start-Sleep -Seconds 3
        $raw2 = Cdp-Eval "(() => { const v = document.querySelector('video'); return v ? JSON.stringify({paused:v.paused, currentTime:+v.currentTime.toFixed(2)}) : '{}'; })()"
        $after = ($raw2 | ConvertFrom-Json).currentTime
        Check "video playback advances" ([double]$after -gt $before) "currentTime $before -> $after"
    } else {
        # Autoplay may be blocked in a fresh profile; start play via the page's own button state if needed.
        $played = Cdp-Eval "(() => { const v = document.querySelector('video'); if (!v) return 'no video'; v.muted = true; return v.play().then(() => 'playing').catch(e => 'error: ' + e.message); })()"
        Start-Sleep -Seconds 3
        $raw2 = Cdp-Eval "(() => { const v = document.querySelector('video'); return v ? JSON.stringify({paused:v.paused, currentTime:+v.currentTime.toFixed(2)}) : '{}'; })()"
        $after = ($raw2 | ConvertFrom-Json)
        Check "video playback advances" ($after.paused -eq $false -and [double]$after.currentTime -gt 0) "$played paused=$($after.paused) currentTime=$($after.currentTime)"
    }
    Capture-Window $main "browser-youtube.png"
} else {
    Write-Output "SKIP  CDP video checks (python/cdp helper unavailable)"
    Capture-Window $main "browser-youtube.png"
}

# --- 3. Tabs: new tab, Wikipedia; second new tab, example.com --------------------
Activate $main
Send-Keys "^t" 1500
Send-Keys "^l" 250
Send-Keys "https://en.wikipedia.org/wiki/Web_browser" 250
Send-Keys "{ENTER}" 350
$t = Wait-Title $main "*Wikipedia*Feather Lite*" 25000
Check "Ctrl+T + typed URL opens Wikipedia in a new tab" ($t -like "*Web browser - Wikipedia*") "title='$t'"
Start-Sleep -Milliseconds 500
Check "address bar shows Wikipedia URL" ((Get-Address $main) -eq "https://en.wikipedia.org/wiki/Web_browser") (Get-Address $main)

Activate $main
Send-Keys "^t" 1500
Send-Keys "^l" 250
Send-Keys "example.com" 250
Send-Keys "{ENTER}" 350
$t = Wait-Title $main "*Example Domain*Feather Lite*" 20000
Check "bare domain opens with https in a tab" ($t -like "*Example Domain*Feather Lite*") "title='$t'"
Start-Sleep -Milliseconds 500
Check "bare domain resolves to https://example.com/" ((Get-Address $main) -eq "https://example.com/") (Get-Address $main)

# --- 4. Tab switching with Ctrl+Shift+Tab / Ctrl+Tab -----------------------------
Activate $main
Send-Keys "^+{TAB}" 600      # back to Wikipedia
$t = Wait-Title $main "*Wikipedia*Feather Lite*" 8000
Check "Ctrl+Shift+Tab switches to the previous tab" ($t -like "*Wikipedia*Feather Lite*") "title='$t'"
Send-Keys "^+{TAB}" 800      # back to YouTube
$t = Wait-Title $main "*YouTube*Feather Lite*" 10000
Check "Ctrl+Shift+Tab again returns to the YouTube tab" ($t -like "*YouTube*Feather Lite*") "title='$t'"
Capture-Window $main "browser-tabs.png"
Send-Keys "^{TAB}" 600       # forward to Wikipedia
$t = Wait-Title $main "*Wikipedia*Feather Lite*" 8000
Check "Ctrl+Tab moves forward again" ($t -like "*Wikipedia*Feather Lite*") "title='$t'"

# --- 5. Close a tab (Ctrl+W) and check remaining tab stays alive ----------------
Send-Keys "^{TAB}" 600       # forward to example.com
$t = Wait-Title $main "*Example Domain*Feather Lite*" 8000
Check "Ctrl+Tab reaches the third tab" ($t -like "*Example Domain*Feather Lite*") "title='$t'"
Send-Keys "^w" 900
$t = Get-Title $main
Check "Ctrl+W closes the active tab without closing the window" ($t -like "*Feather Lite*" -and $t -notlike "*Example Domain*" -and -not $proc.HasExited) "title='$t'"

# --- 6. Close the window and make sure the whole tree exits cleanly --------------
$proc.CloseMainWindow() | Out-Null
$exited = $proc.WaitForExit(12000)
if (-not $exited) {
    Check "window close exits the process" $false "still running after 12 s"
    $proc | Stop-Process -Force
} else {
    $proc.Refresh()
    Check "window close exits cleanly" ($proc.ExitCode -eq 0) "exit=$($proc.ExitCode)"
}
Start-Sleep -Milliseconds 1500
$userData = Join-Path $env:LOCALAPPDATA "FeatherLite\WebView2"
$left = @(Get-CimInstance Win32_Process -Property ProcessId, CommandLine | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($userData, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
Check "no msedgewebview2 processes remain" ($left.Count -eq 0) "remaining=$($left.Count)"

if ($failures.Count -gt 0) {
    Write-Output "FAILED: $($failures -join ', ')"
    exit 1
}
Write-Output "ALL BROWSER CHECKS PASSED"
