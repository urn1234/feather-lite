# Feather Lite

Two native Windows apps in one Rust project:

- **Feather Lite browser** (`FeatherLite.exe`) - a real, Chrome-like tabbed web
  browser. It is a small native Win32/GDI shell (619,520 bytes in the reference
  trial build) that hosts the Microsoft Edge **WebView2** runtime (Chromium).
  YouTube videos play, any modern site renders, tabs and fullscreen work.
- **Feather Reader** (`FeatherReader.exe`) - the original featherweight, no-JavaScript
  reader (1.46 MB). One Win32/GDI process, ~11-16 MB working set, 0% idle CPU. Still
  available for distraction-free text and for `--dump`.

> **15-day trial:** every `FeatherLite.exe` built from this repository (including the
> release downloads) is a **15-day trial** starting on first launch. See
> [15-day trial](#15-day-trial) for how it is enforced and its honest limits.
> `FeatherReader.exe` is not time-limited.

> **Honest memory claim:** the tabbed browser is a Chromium browser, so it uses
> **hundreds of MB** (295-370 MB on simple pages, ~840 MB while a YouTube video is
> playing - measured below). The "featherweight" numbers belong to Feather Reader
> (~11-16 MB), not to the tabbed browser. The tabbed shell is tiny; the embedded
> engine is not. Feather Reader stays reachable from the browser's **Reader** button
> (or `Ctrl+Shift+R`).

![Feather Lite browser with three tabs, playing a YouTube video](docs/browser-youtube.png)

---

## Download and quick start

Requirements for the tabbed browser:

- Windows 10 or 11, 64-bit.
- Microsoft Edge **WebView2 Runtime** (Evergreen). It ships with Windows 11 and is
  already present with Microsoft Edge on most Windows 10 systems.
- `WebView2Loader.dll` must stay **next to `FeatherLite.exe`**. The release zip
  includes it; for source builds copy it from the `webview2-com-sys` crate (command
  below).

**Option A - release zip:** download the latest zip from
[Releases](https://github.com/urn1234/feather-lite/releases/latest), extract it and run
`FeatherLite.exe`. The zip contains `FeatherLite.exe`, `FeatherReader.exe`,
`FeatherReader-console.exe` and `WebView2Loader.dll`.

**Option B - build from source:** see [Build from source](#build-from-source).

Run things directly:

```
FeatherLite.exe
FeatherLite.exe https://en.wikipedia.org/wiki/Web_browser
FeatherLite.exe youtube.com
FeatherLite.exe "rust programming language"
```

If the loader DLL or the runtime is missing, the browser shows an error dialog and
points you to Feather Reader; the reader itself has no such dependency.

### Feather Reader

The original reader is shipped as `FeatherReader.exe`:

```
FeatherReader.exe
FeatherReader.exe https://en.wikipedia.org/wiki/Web_browser
FeatherReader.exe example.com
FeatherReader.exe "rust programming language"
FeatherReader.exe C:\path\to\page.html
```

`FeatherReader-console.exe` is the same reader built with the `console` feature so
`--dump` and `--help` write to the terminal:

```
FeatherReader-console.exe --dump https://example.com
```

From the tabbed browser you can open the current page in Feather Reader with the
**Reader** button, `Ctrl+Shift+R`, or **menu -> Open this page in Feather Reader**.
The browser looks for `FeatherReader.exe` next to itself first (so a `dist\` folder
with both apps works), then `dist\`, `target\release\` and `target\debug\`.

---

## 15-day trial

The repository build of `FeatherLite.exe` is a **15-day trial** (15 x 24 hours).

- **Starts on first launch.** The clock is wall-clock time, so it also runs while the
  app is closed. No account or network connection is needed.
- **Visible countdown.** The right side of the browser status bar shows the remaining
  trial time, e.g. `Trial: 14 days left` (then hours, then minutes).
- **When it ends,** a dialog explains that the trial has ended (with the trial start
  date and time used) and `FeatherLite.exe` exits before any browser window or
  WebView2 process is created. `FeatherReader.exe` keeps working normally.
- **No off switch in the repo.** The trial is compiled unconditionally into
  `FeatherLite.exe`; there is no Cargo feature, command-line flag or environment variable
  that disables it.
- **Redundant, encrypted state.** Trial state is stored offline in several copies:
  one under `HKCU\Software\FeatherLite\Trial`, and files under `%LOCALAPPDATA%` and
  `%APPDATA%` (including one marker inside the WebView2 profile folder). Every copy is
  encrypted and integrity-protected with Windows **DPAPI** in the current user's scope,
  so it cannot be edited, forged from plain text, or copied from another user/machine.
  If one copy is missing or corrupt, the surviving copies restore it and the trial
  continues from the strictest copy found (earliest start, most time used, highest
  clock high-water mark).
- **Clock changes do not give time back.** Usage is tracked monotonically. Setting the
  clock forward consumes the skipped time (and can end the trial early). Setting it
  backward charges the rollback as extra used time, and freezing it behind the
  high-water mark charges that gap on every launch. An expired state stays expired even
  if the clock is moved back afterwards.
- **Fails closed.** If the protected state cannot be produced (for example DPAPI fails),
  the browser refuses to start rather than running untracked.

**Honest limits.** An offline trial whose source and binary are public cannot be made
mathematically unbreakable. A user with full control of the PC can wipe *all* stored
copies at once (which also resets the stored start time), or modify and rebuild/patch
the binary. The design above defeats the usual casual resets - changing the Windows
clock, deleting one file or registry value, editing the stored dates, or restoring a
stale copy alongside current ones - without requiring a server or an account. If you
need hard per-user licensing, add a signed license check against a server.

### How the trial fits together

```
FeatherLite.exe ...
  -> trial::enforce()                              (src\web\trial.rs)
       -> read registry + app-data copies, DPAPI-unprotect, validate magic
       -> merge valid copies: min(start), max(last_seen), max(used)
       -> no valid copy: fresh state { start = now, last_seen = now, used = 0 }
       -> advance(now):
            now >= last_seen  -> used += now - last_seen; last_seen = now
            now <  last_seen  -> used += last_seen - now  (rollback is charged)
       -> used >= 15 days -> Expired; otherwise Active with remaining seconds
       -> DPAPI-protect new state and rewrite every copy (fail closed if protect fails)
  -> Active:  remember remaining seconds -> status_right() shows "Trial: N days left"
  -> Expired: show dialog with start date + time used, return before window creation
```

Plaintext state is a fixed 32-byte record (`FLTRIAL1` magic + three little-endian
`u64` values: start, last_seen, used) protected with `CryptProtectData` using the
entropy `FeatherLite.Trial.v1`. The trial module has 16 unit tests covering the 15-day
boundary, rollback accounting, frozen clocks, sticky expiry, missing/corrupt copies,
merging, fail-closed behavior and DPAPI round-trip/tamper detection. The release
binary is exercised end-to-end by `tools\trial-smoke.ps1`.

---

## Feather Lite browser (tabbed, WebView2)

The window is drawn by our own Win32/GDI code; the page area is a WebView2
controller filling the content rectangle.

![Feather Lite browser with three tabs](docs/browser-tabs.png)

- Chrome-like **tab strip**: rounded active tab on `#DEE1E6`, tab titles, close buttons,
  `+` new tab, loading spinner arc in place of the tab dot while a page loads, middle-click
  closes a tab, up to 20 tabs.
- **Toolbar**: Back, Forward, Reload (becomes Stop while loading), Home, an address
  pill with lock/globe icon and an editable `EDIT` control, **Reader** button,
  **Open in default browser**, and the **menu** button. A thin loading line animates
  under the toolbar while loading.
- **Status bar**: `Ready`, `Loading host...` or a hover hint (`Open this page in Feather
  Reader`, command hints), and on the right the zoom percentage or tab count + shortcuts,
  plus the trial countdown (`Trial: 14 days left`).
- **Address bar**: shows the current URL; click or `Ctrl+L` to edit (pill turns white
  with an accent outline and selects all). `Enter` navigates; `Esc` restores the current
  URL. Typing while the page has focus goes to the page; press `Ctrl+L`/`F6` or click
  the address bar to type a new address. Typing rules:

  | Input | Opens |
  | --- | --- |
  | `example.com`, `https://example.com/page` | that URL (domains default to HTTPS) |
  | `localhost:3000`, `127.0.0.1:8080`, `192.168.x.x`, `[::1]`, `0.0.0.0` | HTTP |
  | `http://...`, `https://...`, `file://...`, `about:...` | as typed |
  | anything else (`rust programming language`) | Google search |

  (`feather://bookmarks` and `feather://history` are reader pages; the tabbed browser
  searches for them instead - open them in Feather Reader.)

- **Real web engine**: HTML5 video (including YouTube 4K), JavaScript, CSS, images,
  cookies, sign-in, forms, WebGL, etc. HTML fullscreen hides the browser chrome and
  fills the screen; `Esc` or exiting fullscreen restores it.
- **Links that ask for a new window** (`target="_blank"`, `window.open`) open in a new
  tab in the same window instead.
- **Menu** (vertical dots): New tab (`Ctrl+T`), Open this page in Feather Reader,
  Open this page in default browser, separator, Zoom in/out/Reset, separator, Developer
  tools (`F12`), About Feather Lite.
- **Open in default browser** hands the current URL to Windows' default browser.

### Shortcuts and controls

| Action | Control |
| --- | --- |
| New tab | `Ctrl+T` or the `+` button |
| Close tab | `Ctrl+W`, the tab's `x`, or middle-click the tab |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Switch tab | click it |
| Focus address bar (selects all) | `Ctrl+L`, `F6`, or click it |
| Navigate / search | `Enter` in the address bar |
| Restore current URL | `Esc` in the address bar |
| Back / Forward | `Alt+Left` / `Alt+Right`, or the toolbar arrows |
| Reload / stop loading | `F5`, `Ctrl+R`, or the reload/stop button |
| Home (Google) | Home button |
| Zoom in / out / reset (per tab, 30%-300%) | `Ctrl++` / `Ctrl+-` / `Ctrl+0`, or the menu |
| Open current page in Feather Reader | `Ctrl+Shift+R`, the **Reader** button, or the menu |
| Open current page in default browser | toolbar button or the menu |
| Developer tools | `F12` or the menu |
| Anything inside the page | normal browser input (clicks, typing, scrolling, video controls) |

### What works, and what doesn't (browser)

**Works** (verified by `tools\browser-smoke.ps1`, 17 checks, and by hand):

- Google start page; YouTube watch page with a real `<video>` playing (`readyState=4`,
  213 s duration, 854x480, current time advancing 8.84 -> 13.18 s); Wikipedia;
  `example.com`; bare-domain normalization to `https://`.
- Multiple tabs: new tab, typed navigation, switching with `Ctrl+Tab` /
  `Ctrl+Shift+Tab`, closing with `Ctrl+W`, new-window links opening as tabs.
- Back/Forward/Reload/Stop/Home, zoom, DevTools, Reader launching
  `FeatherReader.exe` with the current URL, HTML fullscreen, clean window close
  (exit code 0) with no `msedgewebview2.exe` processes left behind.

**Limits you should know:**

- **One shared WebView2 controller for all tabs.** Each tab stores its own URL, title,
  loading state and zoom, but switching tabs navigates the single web view to the stored
  URL. So **back/forward history, scroll position and in-page form state belong to the
  active tab only** and are not preserved when you switch away and come back. (A fix
  would be one controller per tab, which costs even more memory; it is not in v0.2.0.)
- While a page is loading, the address bar is updated from `SourceChanged`; if the edit
  box has focus it is not overwritten.
- Tabs show a coloured dot (and a spinner while loading), not the site's favicon.
- No tab reordering or session restore; a restart opens a fresh Google tab. The
  WebView2 profile (cookies/cache/sign-ins) is persistent, so sites stay signed in.
- `Ctrl+W` closes the active tab; when it is the last tab the browser window closes
  (posting `WM_CLOSE`), like Chrome.
- The browser is 64-bit only (the `WebView2Loader.dll` from `webview2-com-sys` is x64),
  needs the WebView2 Runtime installed, and requires `WebView2Loader.dll` beside the exe.
- `--remote-debugging-port=<port>` launches WebView2 with that localhost DevTools port
  (also via `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` if you set it yourself). It is a
  testing hook - use it only on trusted local networks/machines.
- The browser has no download shelf, bookmark bar, extensions, password manager or
  print UI beyond what WebView2 itself provides.

---

## Feather Reader (the featherweight mode)

Feather Reader is **one native Win32/GDI process**. It has no Chromium, no WebView, no
Electron and **runs no JavaScript**. It downloads a page, strips navigation, scripts,
styles and other layout noise with its own reader extractor, lays the readable text
out itself and paints it directly with GDI.

![Feather Reader showing a Wikipedia article as plain text](docs/reader-wikipedia.png)

- Release binary: **1.46 MB** (`FeatherReader.exe`, 1,527,808 bytes on the reference build)
- **~11-15 MB** working set on reader-friendly pages, 16 MB on a large 1,610-link
  history page (measured, see below)
- **0% idle CPU** in steady state (measured; 0% in 5 of 6 samples, 1.03% in one)
- Window appears in **~0.1-0.3 s** (measured)
- Imports only Windows system DLLs (`kernel32`, `user32`, `gdi32`, `shell32`, `ws2_32`,
  `crypt32`, `secur32` and the Windows UCRT). No MinGW runtime DLLs to ship.

> **Honest claim:** the original goal was "1000x less RAM and CPU than a normal browser".
> That is not physically possible for a native GUI process (a blank Win32 window already
> has a floor of several MB, and a normal browser uses hundreds of MB). What Feather
> Reader actually achieves in our measurements is roughly **29-44x lower working set**
> and **49-113x lower private memory** than Chrome/Brave on the same pages, with
> effectively zero idle CPU. See [Measured results](#measured-results).

### Reader command line

```
FeatherReader [ADDRESS]
FeatherReader --dump <ADDRESS>
FeatherReader --help | --version
```

`--dump` fetches a page, prints reader-mode plain text and stats (status, load time,
source bytes, text size, block/link count), and exits without opening a window.

### What you can type in the reader's address bar

| Input | Opens |
| --- | --- |
| `example.com`, `https://example.com/page` | that URL (bare domains default to HTTPS) |
| `localhost:3000`, `127.0.0.1:8080` | HTTP on the local machine |
| `C:\page.html`, a path that exists, `file:///...` | the local HTML/text file |
| `home`, `about:home`, `feather://home` | the built-in start page |
| `feather://bookmarks` | bookmarks imported from Brave (also linked on the start page) |
| `feather://history` | browsing history imported from Brave (also linked on the start page) |
| anything else (`rust programming language`) | DuckDuckGo Lite search |

### Reader shortcuts and controls

| Action | Control |
| --- | --- |
| Focus address bar (selects all) | `Ctrl+L`, `F6`, or click it |
| Open typed address / search | `Enter` |
| Leave address bar | `Esc` |
| Back / Forward | `Alt+Left` / `Alt+Right`, or the toolbar arrows |
| Reload | `F5` or `Ctrl+R`, or the toolbar button |
| Start page | Home button |
| Scroll | mouse wheel, scrollbar drag, `Up`/`Down`, `PageUp`/`PageDown`, `Space` / `Shift+Space`, `Home` / `End` |
| Follow a link | click it |
| Hand the current page to your default browser | **Open** button |
| Select all text in the address bar | `Ctrl+A` |

The toolbar has Back, Forward, Reload, Home, the address bar and Open. A status bar shows
the hovered link target and page load stats.

### What works, and what doesn't (reader)

**Works**

- HTTP/HTTPS with native TLS (Windows SChannel), gzip, redirects, BOM/header/meta charset
  detection, clear error pages for network and TLS failures.
- `file://` pages and the built-in `feather://home` start page, plus the imported
  `feather://bookmarks` and `feather://history` library pages.
- Reader extraction of: headings, paragraphs, bold/italic/underline/code, links, ordered
  and unordered lists, nested lists, blockquotes, code blocks (`pre`), tables, horizontal
  rules, inline styles and inline `<style>` rules used for hiding (`display:none`,
  `visibility:hidden`, hidden classes/ids).
- Article-body detection (`article`, `main`, `[role=main]`, `[itemprop=articleBody]`,
  `#mw-content-text`, `.mw-parser-output`, `.post-content`, and similar wrappers) so
  language menus, tables of contents and navigation lists are skipped.
- Background loading with stale-result cancellation, history (32 entries), scroll
  position per history entry, resize, DPI-aware layout, adaptive scrollbar.
- Clicking links only allows `http`, `https`, `file` and `feather` URLs. Remote pages
  cannot navigate to `file://`; such links are blocked.

**Doesn't work (by design)**

- No JavaScript, so login flows, SPAs, interactive maps, cookie banners, comments and
  anything rendered client-side are missing or static.
- No images, video, audio, WebGL, fonts or external CSS. CSS is only used for hiding and
  simple emphasis, not layout. (YouTube is a JS shell: use the tabbed browser for it.)
- No forms, cookies, local storage, tabs, bookmarks, extensions, downloads or PDF viewer.
- No proxy or custom certificate settings; TLS uses Windows' trust store.
- Pages larger than 8 MiB are rejected with a notice. Connect timeout 8 s, read/write 12 s,
  total 25 s.
- Reader extraction is heuristic. It is tuned for articles, docs and text pages; heavy
  table pages (e.g. Hacker News) render as a readable but plainer list of cells.

Use the **Open** button to send the current page to your default browser, or the
**Reader**/**Open** buttons in the tabbed browser to move between the two modes.

---

## Importing data from Brave

`tools\import_brave.py` reads your Brave profiles and writes two reader-friendly local
pages into `dist\data\`:

| File | Open in Feather Reader as | Contents |
| --- | --- | --- |
| `dist\data\bookmarks.html` | `feather://bookmarks` | Every bookmark from every Brave profile, grouped by folder, with its host and save date |
| `dist\data\history.html` | `feather://history` | Pages you visited, grouped by profile and day, newest first, with time, host and visit count |

Both pages are linked from the reader's start page under **From Brave**, and the addresses
above work in the reader's address bar, history and reload like any other Feather page.
Reload (`F5`) reloads the file, so re-running the importer updates what you see. The tabbed
browser does not serve `feather://` pages; open them with Feather Reader.

Run the importer again whenever you want fresh data:

```powershell
python tools\import_brave.py
```

How it behaves:

- It only **reads** Brave's files. The `History` SQLite database is copied to a temp folder
  before it is queried, so a running Brave neither blocks the import nor gets modified.
- It imports bookmarks from all profiles and `http`/`https` history entries. Browser-internal
  pages (`chrome-extension://...`, `brave://...`) are skipped because Feather Reader cannot
  open them. History is capped at 5,000 newest entries per profile.
- `--brave-dir` and `--out-dir` override the default Brave folder and output folder.
- The two output pages are **private local data** (your browsing history). They are ignored
  by `.gitignore` (`dist/`); never publish them.

**What does NOT come across:** passwords (`Login Data`), cookies and logged-in sessions,
autofill/payment data (`Web Data`), extensions, open tabs, settings, themes and
subscriptions. They are left untouched in Brave. The tabbed browser has its own separate
WebView2 profile and does not read Brave's data either.

---

## Measured results

Environment: 4 logical cores (Intel Pentium N4200), 3.8 GB usable RAM, Windows, release
builds, 1300x708 window. Numbers are from the development machine; rerun the included
scripts on your own hardware to compare.

### Tabbed browser (FeatherLite.exe + WebView2)

Measured 2026-12-17. A fresh `FeatherLite.exe` process was started per page, given 10 s to
settle after the title stopped changing, then sampled 3 times 1.5 s apart. The total is the
whole tree: `FeatherLite.exe` plus every `msedgewebview2.exe` process using the Feather
Lite profile.

| Page | Processes (shell + WebView2) | Working set (avg of 3 samples) | Private bytes (avg) | CPU over 3 s |
| --- | ---: | ---: | ---: | ---: |
| Google start (`https://www.google.com/`) | 1 + 6 | 362.34 MB (363.3, 361.82, 361.9) | 161.23 MB | 2.04% of one core |
| `https://example.com/` | 1 + 6 | 295.51 MB (295.5, 295.5, 295.52) | 118.34 MB | 0% |
| `https://en.wikipedia.org/wiki/Web_browser` | 1 + 6 | 370.05 MB (370.02, 370.02, 370.1) | 170.27 MB | 0% |
| YouTube watch, video playing 854x480 | 1 + 8 | 840.29 MB (830.75, 844.52, 845.59) | 541.79 MB | 51.22% of one core (while video played) |

- Window appeared in 269 ms (first run after boot), 100-104 ms in the other runs; the page
  title stopped changing at 2.5-3.5 s (+10 s settle).
- Every run closed cleanly with exit code 0 and left **0** WebView2 processes behind.
- YouTube playback was verified through the DevTools protocol: `<video>` `readyState=4`,
  `duration=213` s, 854x480, `currentTime` advancing 8.84 -> 13.18 s over 3 s
  (`tools\browser-smoke.ps1`, 17 checks passed).
- Working set includes shared DLL/engine pages and WebView2 runs several processes
  (browser, GPU, network, storage, renderer, crashpad), so the sum is the honest total
  cost of embedding Chromium. Private bytes is the better "unique cost" number; both are
  shown.
- **Context:** this is normal Chromium-class memory. In the same test setup Brave measured
  384-443 MB and Chrome 580-647 MB (fresh profiles), while Feather Reader is ~12-15 MB.
  The tabbed browser is not featherweight; it is a real browser that plays everything.
  If you want the tiny mode, use Feather Reader (or click **Reader**).

### Feather Reader (release, 1136x728 window, settled 3 s after load)

| Page | Window appears | Working set | Private bytes | Idle CPU |
| --- | ---: | ---: | ---: | ---: |
| Start page (`feather://home`) | 254 ms | 10.90 MB | 2.19 MB | 0% of one core |
| `https://example.com/` | 114 ms | 13.21 MB | 2.78 MB | 0% of one core |
| `https://en.wikipedia.org/wiki/Web_browser` | 131 ms | 15.13 MB | 4.78 MB | 0% of one core |

Working set stayed flat across three samples 0.7 s apart on every page. Fetching and
extracting Wikipedia (421,857 bytes of source HTML reduced to 21,860 characters of text
and 642 links, 343 blocks) took 365 ms with `--dump` in the release build; the window's
status bar reported 673 ms for the in-app load in the screenshot run. Network timings
vary between runs.

A second run after the library feature was added (30 s browser settle) reproduced the
picture: Feather Reader 11.28 / 12.16 / 13.51 MB working set (2.20 / 2.61 / 4.25 MB
private), Chrome 499.65 / 577.62 MB (255.55 / 320.34 MB private), Brave 350.87 / 432.35 MB
(160.53 / 217.00 MB private). That is 41.1x and 42.8x less working set than Chrome, 28.9x
and 32.0x less than Brave, with the same page order (home, example.com, Wikipedia).

### Same pages in normal browsers (comparison for the reader)

Both browsers were started by the script with a brand-new throwaway profile per page, no
extensions, and measured across the entire process tree they spawned, 12 s after the
window appeared.

| Browser | Page | Processes | Working set | Private bytes | Idle CPU (of one core) |
| --- | --- | ---: | ---: | ---: | ---: |
| Chrome | `example.com` | 11 | 580.33 MB | 312.76 MB | 50.99% |
| Chrome | Wikipedia | 11 | 647.12 MB | 360.72 MB | 65.86% |
| Brave | `example.com` | 7 | 383.68 MB | 182.38 MB | 6.12% |
| Brave | Wikipedia | 7 | 442.80 MB | 232.80 MB | 0% |

### Ratios (Feather Reader vs Chrome/Brave)

| Comparison | Working set (run 1 / run 2) | Private bytes (run 1 / run 2) |
| --- | ---: | ---: |
| Feather Reader vs Chrome, `example.com` | **43.9x / 41.1x less** | **112.5x / 97.9x less** |
| Feather Reader vs Chrome, Wikipedia | **42.8x / 42.8x less** | **75.5x / 75.4x less** |
| Feather Reader vs Brave, `example.com` | **29.0x / 28.9x less** | **65.6x / 61.5x less** |
| Feather Reader vs Brave, Wikipedia | **29.3x / 32.0x less** | **48.7x / 51.1x less** |

### Caveats you should know

- Working set includes shared DLL pages, so it overstates each process's unique cost;
  private bytes is the better "what it really costs" number. Both are shown.
- The comparison browsers used fresh profiles. That is fair for memory (normal profiles are
  not smaller) but **not** for CPU: at 12 s Chrome/Brave were still doing first-run
  background work (run 1 showed 51-66% and 0-6% of one core). Given 30 s in run 2 their
  idle CPU fell to 0-3%, and Feather Reader read 0% in most samples and 1.03% once right
  after launch. In steady state all three idle near zero; the memory gap is the durable
  difference.
- These reader numbers are for reader-friendly text pages. JavaScript-heavy sites would
  not render meaningfully in the reader (that is what the tabbed browser is for).
- Timings vary by run and network; memory figures were stable within 0.01 MB across
  samples in a run, and moved by ~1-1.6 MB between runs.

---

## Build from source

Requirements on Windows:

- Rust (stable). Reference builds used Rust 1.100.1 on the GNU toolchain
  (`x86_64-pc-windows-gnu`).
- MinGW-w64 `gcc`/`dlltool`/`ld` on `PATH` for the GNU target (for example
  `C:\feather-tools\mingw64\bin` or MSYS2's `mingw64\bin`). The MSVC target with Visual
  Studio Build Tools should also work, but the verified scripts and sizes above use GNU.
- Microsoft Edge WebView2 Runtime (for running the tabbed browser).
- Python 3 with `websockets` only if you want the CDP YouTube playback check in
  `tools\browser-smoke.ps1` (optional; pass `-NoCdp` or `-Python` to control it).

```powershell
git clone https://github.com/urn1234/feather-lite.git
cd feather-lite

cargo test                        # 40 reader lib tests + 4 URL tests + 16 trial tests
cargo build --release             # builds FeatherLite.exe (15-day trial) and FeatherReader.exe

New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\FeatherLite.exe dist\
Copy-Item target\release\FeatherReader.exe dist\

# Console-only reader build (feature `console`, no browser feature). This overwrites
# target\release\FeatherReader.exe, so copy it to the console name right after:
cargo build --release --bin FeatherReader --no-default-features --features console
Copy-Item target\release\FeatherReader.exe dist\FeatherReader-console.exe

# WebView2 loader (must sit next to FeatherLite.exe; also copy to target\debug\ for dev builds):
$loader = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src\*\webview2-com-sys-0.39.1\x64\WebView2Loader.dll" |
  Select-Object -First 1
Copy-Item $loader.FullName dist\
Copy-Item $loader.FullName target\release\
```

After the console-reader step, rebuild the normal reader if you want `dist\FeatherReader.exe`
refreshed from the current tree (`cargo build --release --bin FeatherReader`).

Cargo configuration (`Cargo.toml`):

- `default = ["browser"]`; `browser = ["dep:webview2-com", "dep:windows"]`; `console = []`.
  There is intentionally **no feature that disables the trial**.
- Bin `FeatherLite` (path `src\web\main.rs`, `required-features = ["browser"]`).
- Bin `FeatherReader` (path `src\main.rs`); library `feather_lite` (`src\lib.rs`).
- The browser uses `webview2-com 0.39` + `windows 0.62` (including
  `Win32_Security_Cryptography` for DPAPI) and `windows-sys 0.52` (including
  `Win32_System_Registry` for the registry copy); the reader keeps its lighter
  `windows-sys 0.52` + `ureq`/`native-tls` stack.
- Release profile: `opt-level = "z"`, full LTO, one codegen unit, `panic = "abort"`,
  symbols stripped. The reader is 1.46 MB; the tabbed shell is 619,520 bytes in the
  reference trial build (the WebView2 runtime is shared and already installed).

If `cargo` prints `NativeCommandError` noise in PowerShell, ignore it unless a `Finished`
or `test result:` line is missing; cargo writes progress to stderr.

### Tests and tools

| File | Purpose |
| --- | --- |
| `src\extract.rs`, `src\layout.rs`, `src\loader.rs`, `src\urls.rs`, `src\model.rs` | Reader library tests inline (`cargo test --lib`, 40 passing) |
| `src\web\app.rs` | Browser unit tests for address normalization and search URLs (4 passing) |
| `src\web\trial.rs` | Trial unit tests: 15-day boundary, rollback/frozen-clock accounting, sticky expiry, missing/corrupt copies, merging, fail-closed, DPAPI round-trip (16 passing) |
| `tools\trial-smoke.ps1` | End-to-end test of the real trial build (45 checks passed on the reference build): seeds DPAPI states (fresh, near-expiry, expired, clock rollback), checks the expiry dialog and text, checks that deleting/corrupting a copy does not reset the trial, checks the status-bar countdown, and cleans up/restores trial state. Needs an interactive desktop |
| `tools\import_brave.py` | Converts Brave bookmarks and history into `dist\data\bookmarks.html` and `dist\data\history.html` (read-only on Brave) |
| `tools\browser-smoke.ps1` | Drives the real tabbed browser with keystrokes: Google launch, YouTube URL + video playback check via CDP, new tabs (Wikipedia, `example.com`), tab switching (`Ctrl+Tab`/`Ctrl+Shift+Tab`), `Ctrl+W`, clean close and leftover-process check; saves window-only PNGs (17 checks) |
| `tools\measure-browser.ps1` | Measures the whole FeatherLite + msedgewebview2 process tree per page |
| `tools\cdp-eval.py` | Small Chrome DevTools Protocol helper: `python tools\cdp-eval.py <port> eval "<js>"`, `navigate <url>`, `targets`; connect to a browser started with `--remote-debugging-port=<port>` |
| `tools\ui-smoke.ps1` | Drives the real Feather Reader window: launches with Wikipedia, types a domain, checks `Ctrl+L`/`F6`/`Ctrl+A`, uses Home/Back/Forward/F5, scrolls, clicks a link, runs a search, opens `feather://bookmarks` and `feather://history`, closes via `WM_CLOSE`; saves screenshots |
| `tools\capture-window.ps1` | Saves a PNG of a running window (window rectangle only) |
| `tools\measure.ps1` | Measures Feather Reader and optionally Chrome/Brave process trees (memory, CPU, startup) |

Running the smoke tests (all need an interactive desktop session because they send real
keystrokes/clicks and/or show real dialogs):

```powershell
# Tabbed browser end-to-end (pass -Python if python is not on PATH, or -NoCdp)
powershell -NoProfile -ExecutionPolicy Bypass -File tools\browser-smoke.ps1 `
  -Exe target\release\FeatherLite.exe -OutDir screenshots\release `
  -Python "C:\Path\To\python.exe"

# 15-day trial end-to-end (defaults to target\release\FeatherLite.exe)
powershell -NoProfile -ExecutionPolicy Bypass -File tools\trial-smoke.ps1

# Reader UI end-to-end
powershell -NoProfile -ExecutionPolicy Bypass -File tools\ui-smoke.ps1 `
  -Exe target\release\FeatherReader.exe -OutDir screenshots\release
```

Remember: only one Feather Lite browser instance can use the WebView2 profile at a time.
`tools\trial-smoke.ps1` seeds and restores the trial state on the machine it runs on, so
run it on a test machine or after reading the script first. `tools\browser-smoke.ps1` also
works with a browser built from this repo (which carries the trial); on a fresh trial the
status bar shows `Trial: 15 days left`.

---

## Project layout

```
feather-lite/
├── Cargo.toml
├── Cargo.lock
├── LICENSE                    # MIT
├── README.md
├── .gitignore                 # ignores target/, dist/, measurements/, screenshots/
├── docs/
│   ├── browser-tabs.png
│   ├── browser-youtube.png
│   └── reader-wikipedia.png
├── tools/
│   ├── browser-smoke.ps1
│   ├── measure-browser.ps1
│   ├── trial-smoke.ps1
│   ├── cdp-eval.py
│   ├── ui-smoke.ps1
│   ├── measure.ps1
│   ├── capture-window.ps1
│   └── import_brave.py        # Brave bookmarks + history converter
└── src/
    ├── main.rs                # FeatherReader entry: CLI: --dump, --help, --version, GUI
    ├── lib.rs                 # reader module exports
    ├── urls.rs                # reader address normalization, link resolution
    ├── loader.rs              # reader HTTP(S) via ureq + native-tls, file://, feather://home
    ├── home.rs                # reader start page HTML
    ├── model.rs               # reader Page / Block / Span / stats
    ├── extract.rs             # HTML -> reader blocks (scraper + ego-tree)
    ├── layout.rs              # reader line breaking and link hit testing
    ├── ui/                    # reader Win32 window, state, GDI
    │   ├── mod.rs
    │   ├── app.rs
    │   ├── render.rs
    │   └── gdi.rs
    └── web/                   # FeatherLite tabbed browser
        ├── main.rs            # trial check, Win32 window, EDIT address bar, message loop, CLI
        ├── app.rs             # tabs, layout, navigation, shortcuts, menu, URL tests
        ├── render.rs          # Chrome-like GDI painting (tabs, toolbar, status)
        ├── gdi.rs             # fonts, shapes, icons, double buffering
        ├── trial.rs           # 15-day trial: DPAPI state, redundant copies, rollback accounting
        └── webview.rs         # WebView2 environment/controller and event wiring
```

`target/`, `dist/`, `measurements/` and `screenshots/` are local output folders and are
ignored by git.

### How the tabbed browser fits together

```
FeatherLite.exe [address] [--remote-debugging-port=N]
  -> trial::enforce()                                   (web\trial.rs)
       -> read/merge DPAPI copies, advance usage, write back
       -> Expired: expiry dialog, exit before any window or WebView2 is created
  -> src\web\main.rs parses args, creates the Win32 window, address-bar EDIT, DPI layout
  -> BrowserApp::new()                                  (web\app.rs, tabs in memory)
  -> web\webview.rs creates the WebView2 environment and controller for the window
       -> event callbacks (NavigationStarting, SourceChanged, HistoryChanged,
          NavigationCompleted, DocumentTitleChanged, NewWindowRequested,
          ContainsFullScreenElementChanged, AcceleratorKeyPressed) -> BrowserApp
  -> address bar Enter -> normalize_input() -> WebView2 Navigate()
  -> WebView2 fills the content rectangle; chrome is painted by web\render.rs in WM_PAINT
     (status_right() appends "Trial: N days left" while the trial is active)
  -> Ctrl+T / new-window link -> new Tab in BrowserApp; switching tabs navigates the
     single WebView2 controller to the tab's stored URL
  -> Reader button / Ctrl+Shift+R -> spawn FeatherReader.exe <current URL>
  -> window close -> controller.Close() -> process exits with code 0
```

### How Feather Reader fits together

```
FeatherReader.exe [address]
  -> main.rs parses args
  -> ui::run() creates the native window
       -> App::submit_address() / normalize_input()       (urls.rs)
       -> loader::load() on a background thread           (ureq + native-tls, 8 MiB cap)
       -> WM_APP_LOADED -> extract::extract_html()         (scraper -> Page of blocks)
       -> layout::Layout::new()                           (measure runs, wrap lines)
       -> render.rs paints to a backbuffer, GDI blits it  (only on WM_PAINT)
```

Links are hit-tested against the same `Layout`; clicks call the loader again. Navigation
generations make sure a slow earlier load can never overwrite a newer page.

---

## Privacy and safety notes

**Tabbed browser (FeatherLite.exe)**

- Because it is a real Chromium view, pages run JavaScript and can use cookies, local
  storage and sign-ins like any normal browser.
- It keeps a **persistent WebView2 profile** in `%LOCALAPPDATA%\FeatherLite\WebView2`
  (cookies, cache, service workers, saved sign-ins). Delete that folder to reset the
  browser to a clean state.
- The **15-day trial** stores small encrypted state records offline: a binary value under
  `HKCU\Software\FeatherLite\Trial` and files `%LOCALAPPDATA%\FeatherLite\trial.dat`,
  `%APPDATA%\FeatherLite\trial.dat` and `%LOCALAPPDATA%\FeatherLite\WebView2\.fltrial`.
  They contain only the trial start time, clock high-water mark and used seconds,
  protected with Windows DPAPI for the current user. No trial data is sent over the
  network. Deleting *all* copies starts a new trial (see [15-day trial](#15-day-trial)).
- `--remote-debugging-port=<port>` opens a localhost-only DevTools endpoint for testing;
  don't leave it enabled when you don't need it.
- **Open in default browser** and **Reader** only launch external programs for the active
  `http`/`https`/`file` URL after you click the button or press the shortcut.
- Process cleanup closes the controller on `WM_DESTROY`; no Feather Lite window or
  WebView2 process is left running after closing the window.

**Feather Reader (FeatherReader.exe)**

- No JavaScript engine, so no script execution, no popups, no trackers that rely on JS.
- No persistent cookies, cache, history file or profile. Everything lives in memory and
  dies with the process. The only local data it reads is what the importer wrote to
  `dist\data\` (static HTML you can delete at any time). That folder contains your
  browsing history, so treat it as private; nothing in it is uploaded anywhere.
- HTTPS certificates are verified by Windows SChannel (through `native-tls`); plain HTTP
  pages still load but the status bar shows the host.
- Remote pages cannot navigate to `file://`; `javascript:`, `mailto:`, `tel:`, `data:` and
  `blob:` links are dropped.
- The Open button calls `ShellExecuteW` on the current URL only after a button click.
- `--dump` writes only to stdout/stderr. Setting `FEATHER_DEBUG_NET=1` prints raw network
  errors to stderr for troubleshooting.
- Reading local files is limited to the same 8 MiB cap as web pages.

---

## License

MIT - see [LICENSE](LICENSE).

---

## Possible next steps

- One WebView2 controller per tab for true independent back/forward history and scroll
  position (at a further memory cost), plus session restore and tab reordering.
- Favicons in tabs, a download UI, permission prompts, find-in-page, and a bookmarks bar
  for the tabbed browser.
- Find-in-page (`Ctrl+F`), copy selection, image placeholders and a session cookie jar for
  the reader; saving new bookmarks from inside Feather Reader (today `feather://bookmarks`
  is read-only from Brave).
- An option to open `feather://bookmarks` / `feather://history` directly from the browser
  by handing them to Feather Reader.
- For commercial licensing, a signed license key / server-backed activation on top of the
  current offline trial.

None of these are needed for the core experience. The reader stays deliberately tiny; the
tabbed browser deliberately trades memory for full site/video compatibility.
