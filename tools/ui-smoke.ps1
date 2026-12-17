param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FeatherUi {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, StringBuilder lParam);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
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

function Get-Text([IntPtr]$hwnd) {
    # WM_GETTEXT works across processes, including child controls such as EDIT.
    $sb = New-Object System.Text.StringBuilder 1024
    [FeatherUi]::SendMessage($hwnd, 0x000D, [IntPtr]1024, $sb) | Out-Null
    return $sb.ToString()
}

function Get-EditText([IntPtr]$main) {
    $edit = [FeatherUi]::FindWindowEx($main, [IntPtr]::Zero, "EDIT", $null)
    if ($edit -eq [IntPtr]::Zero) { throw "EDIT child not found" }
    return Get-Text $edit
}

function Wait-Title([IntPtr]$main, [string]$pattern, [int]$timeoutMs = 25000) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        $t = Get-Text $main
        if ($t -like $pattern) { return $t }
        Start-Sleep -Milliseconds 100
    }
    throw "Timed out waiting for title '$pattern' (current: '$(Get-Text $main)')"
}

function LParam([int]$x, [int]$y) {
    return [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
}

function Click-Client([IntPtr]$main, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [FeatherUi]::PostMessage($main, 0x0201, [IntPtr]1, $lp) | Out-Null
    Start-Sleep -Milliseconds 60
    [FeatherUi]::PostMessage($main, 0x0202, [IntPtr]::Zero, $lp) | Out-Null
}

function Key-Main([IntPtr]$main, [int]$vk) {
    [FeatherUi]::PostMessage($main, 0x0100, [IntPtr]$vk, [IntPtr]::Zero) | Out-Null
}

function Capture([IntPtr]$main, [string]$name) {
    $rect = New-Object FeatherUi+RECT
    [FeatherUi]::GetWindowRect($main, [ref]$rect) | Out-Null
    $w = $rect.Right - $rect.Left
    $h = $rect.Bottom - $rect.Top
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size $w, $h))
    if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Force $OutDir | Out-Null }
    $path = Join-Path $OutDir $name
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    return $path
}

function Activate([IntPtr]$main, [int]$procId) {
    for ($attempt = 0; $attempt -lt 10; $attempt++) {
        [FeatherUi]::ShowWindow($main, 9) | Out-Null
        [FeatherUi]::ForceForeground($main) | Out-Null
        Start-Sleep -Milliseconds 200
        if ([FeatherUi]::GetForegroundWindow() -eq $main) { break }
    }
    $fg = [FeatherUi]::GetForegroundWindow()
    Check "main window is foreground before typing" ($fg -eq $main) "fg=$fg main=$main"
    Start-Sleep -Milliseconds 150
}

$failures = New-Object System.Collections.Generic.List[string]
function Check([string]$name, [bool]$ok, [string]$detail = "") {
    if ($ok) { Write-Output "PASS  $name  $detail" }
    else { Write-Output "FAIL  $name  $detail"; $failures.Add($name) | Out-Null }
}

Get-Process FeatherReader -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300
New-Item -ItemType Directory -Force $OutDir | Out-Null

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $Exe -ArgumentList "https://en.wikipedia.org/wiki/Web_browser" -PassThru
$main = [IntPtr]::Zero
$hwSw = [System.Diagnostics.Stopwatch]::StartNew()
while ($hwSw.ElapsedMilliseconds -lt 10000) {
    $proc.Refresh()
    if ($proc.HasExited) { throw "FeatherReader exited early with code $($proc.ExitCode)" }
    $hw = $proc.MainWindowHandle
    $wt = $proc.MainWindowTitle
    if ($hw -ne [IntPtr]::Zero -and $wt -notlike "*.exe") { $main = $hw; break }
    Start-Sleep -Milliseconds 50
}
if ($main -eq [IntPtr]::Zero) { throw "No main window handle" }
$t = Wait-Title $main "*Wikipedia*"
Check "wikipedia loads from CLI argument" $true "title='$t' in $($sw.ElapsedMilliseconds) ms"
Check "wikipedia address bar shows URL" ((Get-EditText $main) -eq "https://en.wikipedia.org/wiki/Web_browser") (Get-EditText $main)
Check "wikipedia title is article title" ($t -like "Web browser - Wikipedia*Feather Lite") $t
Capture $main "smoke-1-wikipedia.png" | Out-Null

Activate $main $proc.Id
[System.Windows.Forms.SendKeys]::SendWait("^l")
Start-Sleep -Milliseconds 200
[System.Windows.Forms.SendKeys]::SendWait("example.com")
Start-Sleep -Milliseconds 150
Check "typing replaces selected address" ((Get-EditText $main) -eq "example.com") (Get-EditText $main)
Capture $main "smoke-2-typing.png" | Out-Null
[System.Windows.Forms.SendKeys]::SendWait("{F6}")
Start-Sleep -Milliseconds 150
[System.Windows.Forms.SendKeys]::SendWait("example.net")
Start-Sleep -Milliseconds 150
Check "F6 selects the address so typing replaces it" ((Get-EditText $main) -eq "example.net") (Get-EditText $main)
[System.Windows.Forms.SendKeys]::SendWait("^a")
Start-Sleep -Milliseconds 100
[System.Windows.Forms.SendKeys]::SendWait("example.com")
Start-Sleep -Milliseconds 150
Check "Ctrl+A selects the whole address" ((Get-EditText $main) -eq "example.com") (Get-EditText $main)
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
$t = Wait-Title $main "Example Domain*"
Check "Enter navigates to typed domain" $true "title='$t'"
Start-Sleep -Milliseconds 300
Check "address bar resolves to https URL" ((Get-EditText $main) -eq "https://example.com/") (Get-EditText $main)
Capture $main "smoke-3-example.png" | Out-Null

Click-Client $main 135 26
$t = Wait-Title $main "Feather Lite"
Start-Sleep -Milliseconds 250
Check "Home button returns to start page" ($t -eq "Feather Lite" -and (Get-EditText $main) -eq "feather://home") "title='$t' addr='$(Get-EditText $main)'"
Capture $main "smoke-4-home.png" | Out-Null

Click-Client $main 235 429
$t = Wait-Title $main "Example Domain*"
Start-Sleep -Milliseconds 250
Check "clicking a page link navigates" $true "title='$t'"

Click-Client $main 27 26
$t = Wait-Title $main "Feather Lite"
Start-Sleep -Milliseconds 200
Check "Back button restores previous page" ($t -eq "Feather Lite") "title='$t'"

Click-Client $main 63 26
$t = Wait-Title $main "Example Domain*"
Start-Sleep -Milliseconds 200
Check "Forward button restores next page" $true "title='$t'"

Key-Main $main 0x74
Start-Sleep -Milliseconds 1200
Check "F5 reload keeps page" ((Get-Text $main) -like "Example Domain*Feather Lite") (Get-Text $main)

Click-Client $main 135 26
$t = Wait-Title $main "Feather Lite"
Start-Sleep -Milliseconds 250
Key-Main $main 0x22
Start-Sleep -Milliseconds 200
Key-Main $main 0x22
Start-Sleep -Milliseconds 300
Capture $main "smoke-5-scrolled.png" | Out-Null
Key-Main $main 0x24
Start-Sleep -Milliseconds 250
Check "PageDown/Home scroll without crashing" ((Get-Text $main) -eq "Feather Lite") (Get-Text $main)

Activate $main $proc.Id
[System.Windows.Forms.SendKeys]::SendWait("^l")
Start-Sleep -Milliseconds 200
[System.Windows.Forms.SendKeys]::SendWait("rust programming language{ENTER}")
$t = Wait-Title $main "*DuckDuckGo*" 30000
Start-Sleep -Milliseconds 300
$addr = Get-EditText $main
Check "search terms open DuckDuckGo Lite" ($addr -eq "https://lite.duckduckgo.com/lite/?q=rust%20programming%20language") "title='$t' addr='$addr'"
Capture $main "smoke-6-search.png" | Out-Null

Activate $main $proc.Id
[System.Windows.Forms.SendKeys]::SendWait("^l")
Start-Sleep -Milliseconds 200
[System.Windows.Forms.SendKeys]::SendWait("feather://bookmarks{ENTER}")
$t = Wait-Title $main "*Bookmarks from Brave*" 15000
Start-Sleep -Milliseconds 300
Check "feather://bookmarks opens the imported bookmarks" ($t -like "Bookmarks from Brave*") "title='$t'"
Check "bookmarks address stays feather://bookmarks" ((Get-EditText $main) -eq "feather://bookmarks") (Get-EditText $main)
Capture $main "smoke-7-bookmarks.png" | Out-Null

Activate $main $proc.Id
[System.Windows.Forms.SendKeys]::SendWait("^l")
Start-Sleep -Milliseconds 200
[System.Windows.Forms.SendKeys]::SendWait("feather://history{ENTER}")
$t = Wait-Title $main "*History from Brave*" 20000
Start-Sleep -Milliseconds 400
Check "feather://history opens the imported history" ($t -like "History from Brave*") "title='$t'"
Check "history address stays feather://history" ((Get-EditText $main) -eq "feather://history") (Get-EditText $main)
Capture $main "smoke-8-history.png" | Out-Null

$closePosted = [FeatherUi]::PostMessage($main, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
$exited = $proc.WaitForExit(5000)
if (-not $exited) {
    Check "WM_CLOSE exits the process" $false "closePosted=$closePosted exited=$($proc.HasExited)"
    $proc | Stop-Process -Force
} else {
    Check "WM_CLOSE exits the process" ($proc.ExitCode -eq 0) "exit=$($proc.ExitCode)"
}

if ($failures.Count -gt 0) {
    Write-Output "FAILED: $($failures -join ', ')"
    exit 1
}
Write-Output "ALL UI CHECKS PASSED"
