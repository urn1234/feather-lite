//! Built-in home page. It goes through the same extractor and layout as every other page.

pub const HOME_HTML: &str = r#"<!doctype html>
<html>
<head><title>Feather Lite</title></head>
<body>
<article>
<h1>Feather Lite</h1>
<p><em>A fast, reader-first web browser written in Rust. No Chromium. No JavaScript. No bloat.</em></p>
<p>Type a web address or a search term in the bar above and press Enter. Feather fetches the page, strips out scripts, ads and layout noise, and renders just the words.</p>
<h2>Try a page</h2>
<ul>
<li><a href="https://en.wikipedia.org/wiki/Web_browser">Wikipedia: Web browser</a> — a typical reference article.</li>
<li><a href="https://news.ycombinator.com/">Hacker News</a> — a table-based front page.</li>
<li><a href="https://example.com/">Example.com</a> — the classic minimal page.</li>
<li><a href="https://doc.rust-lang.org/book/">The Rust Programming Language</a> — long-form documentation.</li>
</ul>
<h2>From Brave</h2>
<ul>
<li><a href="feather://bookmarks">Bookmarks from Brave</a> — every bookmark, grouped by folder.</li>
<li><a href="feather://history">History from Brave</a> — pages you visited, grouped by day.</li>
</ul>
<h2>Why it is light</h2>
<ul>
<li>One native process with a small Win32 interface. No bundled browser engine.</li>
<li>Pages are reduced to readable text before rendering; JavaScript never runs.</li>
<li>Idle CPU use is effectively zero: the window repaints only when something changes.</li>
</ul>
<h2>Shortcuts</h2>
<ul>
<li><strong>Ctrl+L</strong> or <strong>F6</strong> — focus the address bar</li>
<li><strong>Alt+Left / Alt+Right</strong> — back / forward</li>
<li><strong>F5</strong> — reload &middot; <strong>Home</strong> button — this page</li>
<li><strong>Page Up / Page Down / Space</strong> — scroll &middot; <strong>Home / End</strong> — top / bottom</li>
<li><strong>Open</strong> button — send this page to your default browser when you need JavaScript</li>
</ul>
<h2>Honest limits</h2>
<p>Sites that require JavaScript, sign-in flows, video or WebGL will not work here. Use the <strong>Open</strong> button for those. On pages that do work, expect a small fraction of a normal browser's memory, not a thousandth: even a tiny native window has a floor.</p>
</article>
</body>
</html>"#;
