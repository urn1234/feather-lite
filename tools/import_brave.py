#!/usr/bin/env python3
"""Bring Brave bookmarks and history into Feather Lite's local library.

Reads Brave's profile files read-only. The History SQLite database is copied to
a temporary folder before it is queried, so a running Brave never blocks the
import and nothing inside the Brave profile is modified or deleted.

Output (default: <project>/dist/data):
    bookmarks.html  ->  opened in Feather Lite as  feather://bookmarks
    history.html    ->  opened in Feather Lite as  feather://history

Passwords (Login Data), cookies, autofill/payment data (Web Data), extensions,
settings and sessions are deliberately not read or converted: Feather Lite has
no password manager, cookie jar or extension support, so there is nothing it
could do with them. They stay untouched in Brave.

Usage:
    python tools/import_brave.py
    python tools/import_brave.py --out-dir "C:\\some\\folder"
"""

import argparse
import datetime
import html
import json
import os
import re
import shutil
import sqlite3
import sys
import tempfile
from urllib.parse import urlsplit

CHROME_EPOCH = datetime.datetime(1601, 1, 1)
DAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]
MONTH_NAMES = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
]
ROOT_LABELS = [
    ("bookmark_bar", "Bookmarks bar"),
    ("other", "Other bookmarks"),
    ("synced", "Mobile bookmarks"),
]
MAX_HISTORY_PER_PROFILE = 5000
MAX_TITLE_CHARS = 140


def esc(value):
    return html.escape(value or "", quote=True)


def clean(value):
    return " ".join((value or "").split())


def clip(text, limit=MAX_TITLE_CHARS):
    if len(text) <= limit:
        return text
    return text[: limit - 1].rstrip() + "\u2026"


def chrome_time(value):
    """Brave/Chromium timestamps are microseconds since 1601-01-01 UTC."""
    try:
        micros = int(value)
    except (TypeError, ValueError):
        return None
    if micros <= 0:
        return None
    try:
        # Values are stored in UTC; convert to local wall-clock time for display.
        utc = CHROME_EPOCH + datetime.timedelta(microseconds=micros)
        return utc.replace(tzinfo=datetime.timezone.utc).astimezone().replace(tzinfo=None)
    except (OverflowError, OSError, ValueError):
        return None


def long_date(dt):
    return f"{DAY_NAMES[dt.weekday()]} {dt.day} {MONTH_NAMES[dt.month - 1]} {dt.year}"


def host_label(url):
    try:
        parts = urlsplit(url)
    except ValueError:
        return url
    netloc = parts.netloc.rsplit("@", 1)[-1]
    if netloc.lower().startswith("www."):
        netloc = netloc[4:]
    return netloc or parts.scheme or url


def fallback_title(url):
    try:
        parts = urlsplit(url)
    except ValueError:
        return clip(url)
    host = parts.netloc.rsplit("@", 1)[-1]
    if host.lower().startswith("www."):
        host = host[4:]
    path = parts.path.rstrip("/")
    if parts.query:
        path += "?" + parts.query
    text = clean(host + path)
    return clip(text) if text else clip(url)


def render_page(title, body):
    lines = [
        "<!doctype html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        f"<title>{esc(title)}</title>",
        "</head>",
        "<body>",
        "<article>",
        *body,
        "</article>",
        "</body>",
        "</html>",
        "",
    ]
    return "\n".join(lines)


# --------------------------------------------------------------------------
# Bookmarks
# --------------------------------------------------------------------------

def collect_bookmark_stats(node):
    urls = 0
    folders = 0
    for child in node.get("children", []) or []:
        if not isinstance(child, dict):
            continue
        if child.get("type") == "url":
            urls += 1
        elif child.get("type") == "folder":
            folders += 1
            sub_urls, sub_folders = collect_bookmark_stats(child)
            urls += sub_urls
            folders += sub_folders
    return urls, folders


def has_urls(node):
    for child in node.get("children", []) or []:
        if not isinstance(child, dict):
            continue
        if child.get("type") == "url":
            return True
        if child.get("type") == "folder" and has_urls(child):
            return True
    return False


def bookmark_item(node):
    url = (node.get("url") or "").strip()
    if not url:
        return None
    title = clean(node.get("name")) or fallback_title(url)
    title = clip(title, 160)
    saved = chrome_time(node.get("date_added"))
    meta = host_label(url)
    if saved:
        meta += ", saved " + saved.strftime("%Y-%m-%d")
    return f'<li><a href="{esc(url)}">{esc(title)}</a> \u2014 {esc(meta)}</li>'


def render_folder(node, out, level, counters):
    """Emit a folder heading, its direct bookmarks, then nested folders."""
    children = [c for c in (node.get("children") or []) if isinstance(c, dict)]
    urls = [c for c in children if c.get("type") == "url"]
    folders = [c for c in children if c.get("type") == "folder" and has_urls(c)]
    if not urls and not folders:
        return
    name = clean(node.get("name")) or "Untitled folder"
    counters["folders"] += 1
    heading = min(level, 5)
    out.append(f"<h{heading}>{esc(name)}</h{heading}>")
    if urls:
        out.append("<ul>")
        for child in urls:
            item = bookmark_item(child)
            if item:
                out.append(item)
                counters["bookmarks"] += 1
        out.append("</ul>")
    for child in folders:
        render_folder(child, out, level + 1, counters)


def render_root(root_node, label, out, counters):
    children = [c for c in (root_node.get("children") or []) if isinstance(c, dict)]
    if len(children) == 1 and children[0].get("type") == "folder":
        child = children[0]
        if clean(child.get("name")).lower() == label.lower():
            rendered = counters["folders"]
            render_folder(child, out, 2, counters)
            return rendered != counters["folders"]
    urls = [c for c in children if c.get("type") == "url"]
    folders = [c for c in children if c.get("type") == "folder" and has_urls(c)]
    if not urls and not folders:
        return False
    out.append(f"<h2>{esc(label)}</h2>")
    if urls:
        out.append("<ul>")
        for child in urls:
            item = bookmark_item(child)
            if item:
                out.append(item)
                counters["bookmarks"] += 1
        out.append("</ul>")
    for child in folders:
        render_folder(child, out, 3, counters)
    return True


def read_bookmarks(profile_dir):
    path = os.path.join(profile_dir, "Bookmarks")
    if not os.path.isfile(path):
        return None
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return json.load(handle)
    except (OSError, ValueError) as error:
        print(f"  warning: could not read {path}: {error}", file=sys.stderr)
        return None


# --------------------------------------------------------------------------
# History
# --------------------------------------------------------------------------

def read_history(profile_dir, label):
    path = os.path.join(profile_dir, "History")
    result = {"entries": [], "skipped": 0, "undated": 0, "truncated": 0}
    if not os.path.isfile(path):
        return result
    temp_dir = tempfile.mkdtemp(prefix="feather-brave-")
    try:
        copy = os.path.join(temp_dir, "History")
        shutil.copy2(path, copy)
        connection = sqlite3.connect(copy)
        try:
            rows = connection.execute(
                "SELECT url, title, visit_count, last_visit_time FROM urls"
            ).fetchall()
        finally:
            connection.close()
    except (OSError, sqlite3.Error) as error:
        print(f"  warning: could not read {label} history: {error}", file=sys.stderr)
        return result
    finally:
        shutil.rmtree(temp_dir, ignore_errors=True)

    entries = []
    for url, title, visits, last_visit in rows:
        try:
            parts = urlsplit(url or "")
        except ValueError:
            result["skipped"] += 1
            continue
        if parts.scheme.lower() not in ("http", "https"):
            # Internal pages (chrome-extension://, brave://, chrome://) can't be opened here.
            result["skipped"] += 1
            continue
        when = chrome_time(last_visit)
        if when is None:
            result["undated"] += 1
        entries.append(
            {
                "url": url,
                "title": clean(title) or fallback_title(url),
                "visits": max(1, int(visits or 1)),
                "time": when,
            }
        )

    entries.sort(key=lambda e: (e["time"] is not None, e["time"] or CHROME_EPOCH), reverse=True)
    if len(entries) > MAX_HISTORY_PER_PROFILE:
        result["truncated"] = len(entries) - MAX_HISTORY_PER_PROFILE
        entries = entries[:MAX_HISTORY_PER_PROFILE]
    result["entries"] = entries
    return result


def history_item(entry):
    when = entry["time"]
    if when is not None:
        stamp = when.strftime("%Y-%m-%d %H:%M")
    else:
        stamp = "unknown date    "
    title = clip(entry["title"], MAX_TITLE_CHARS)
    visits = entry["visits"]
    visit_text = "1 visit" if visits == 1 else f"{visits} visits"
    meta = f"{host_label(entry['url'])} \u00b7 {visit_text}"
    return f'<li>{stamp} \u2014 <a href="{esc(entry["url"])}">{esc(title)}</a> ({esc(meta)})</li>'


def render_history_profile(out, label, result):
    entries = result["entries"]
    if not entries:
        return
    days = []
    seen = set()
    for entry in entries:
        key = entry["time"].strftime("%Y-%m-%d") if entry["time"] is not None else ""
        if key not in seen:
            seen.add(key)
            days.append(key)
    out.append(f"<h2>{esc(label)}</h2>")
    note = f"{len(entries)} pages on {len(days)} days, newest first."
    extras = []
    if result["skipped"]:
        extras.append(f"{result['skipped']} browser-internal pages skipped")
    if result["undated"]:
        extras.append(f"{result['undated']} entries had no visit time")
    if result["truncated"]:
        extras.append(f"{result['truncated']} older entries not listed")
    if extras:
        note += " " + "; ".join(extras) + "."
    out.append(f"<p>{esc(note)}</p>")

    current_day = None
    list_open = False
    for entry in entries:
        when = entry["time"]
        day_key = when.strftime("%Y-%m-%d") if when is not None else ""
        if day_key != current_day:
            if list_open:
                out.append("</ul>")
                list_open = False
            if when is not None:
                out.append(f"<h3>{esc(long_date(when))}</h3>")
            else:
                out.append("<h3>Undated entries</h3>")
            out.append("<ul>")
            list_open = True
            current_day = day_key
        out.append(history_item(entry))
    if list_open:
        out.append("</ul>")


# --------------------------------------------------------------------------
# Driver
# --------------------------------------------------------------------------

def find_profiles(user_data):
    names = []
    if os.path.isdir(os.path.join(user_data, "Default")):
        names.append("Default")
    numbered = []
    try:
        for entry in os.listdir(user_data):
            if re.fullmatch(r"Profile \d+", entry) and os.path.isdir(os.path.join(user_data, entry)):
                numbered.append((int(entry.split()[1]), entry))
    except OSError:
        pass
    names.extend(entry for _, entry in sorted(numbered))
    return names


def main():
    default_out = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "dist", "data")
    local_app_data = os.environ.get("LOCALAPPDATA", "")
    default_brave = os.path.join(local_app_data, "BraveSoftware", "Brave-Browser", "User Data")

    parser = argparse.ArgumentParser(description="Import Brave bookmarks and history for Feather Lite.")
    parser.add_argument("--brave-dir", default=default_brave, help="Brave 'User Data' folder")
    parser.add_argument("--out-dir", default=default_out, help="folder for bookmarks.html and history.html")
    args = parser.parse_args()

    if not os.path.isdir(args.brave_dir):
        print(f"error: Brave user data folder not found: {args.brave_dir}", file=sys.stderr)
        return 1
    os.makedirs(args.out_dir, exist_ok=True)

    profiles = find_profiles(args.brave_dir)
    if not profiles:
        print(f"error: no Brave profiles found in {args.brave_dir}", file=sys.stderr)
        return 1

    now = datetime.datetime.now()
    imported_on = long_date(now)
    print(f"Brave user data: {args.brave_dir}")
    print(f"Profiles: {', '.join(profiles)}")

    # ---- bookmarks ----
    bookmark_sections = []
    bookmark_profiles = 0
    bookmark_total = 0
    folder_total = 0
    for profile in profiles:
        profile_dir = os.path.join(args.brave_dir, profile)
        data = read_bookmarks(profile_dir)
        if not isinstance(data, dict):
            continue
        roots = data.get("roots") or {}
        counters = {"bookmarks": 0, "folders": 0}
        section = []
        for key, label in ROOT_LABELS:
            root_node = roots.get(key)
            if isinstance(root_node, dict):
                render_root(root_node, label, section, counters)
        if counters["bookmarks"]:
            bookmark_profiles += 1
            bookmark_total += counters["bookmarks"]
            folder_total += counters["folders"]
            bookmark_sections.append(f"<h2>{esc(profile)}</h2>")
            bookmark_sections.append(
                f"<p>{counters['bookmarks']} bookmarks in {counters['folders']} folders.</p>"
            )
            bookmark_sections.extend(section)
            print(f"Bookmarks {profile}: {counters['bookmarks']} bookmarks in {counters['folders']} folders")
        else:
            print(f"Bookmarks {profile}: none")

    bookmark_body = [
        "<h1>Bookmarks from Brave</h1>",
        f"<p>Imported on {esc(imported_on)} from Brave: {bookmark_total} bookmarks in "
        f"{folder_total} folders across {bookmark_profiles} profile(s). "
        "Open a bookmark by clicking its title.</p>",
        '<p><a href="feather://history">History from Brave</a> \u00b7 '
        '<a href="feather://home">Feather Lite home</a></p>',
    ]
    if bookmark_sections:
        bookmark_body.extend(bookmark_sections)
    else:
        bookmark_body.append("<p>Brave's bookmark files were not found, so there is nothing to show yet.</p>")
    bookmarks_html = render_page("Bookmarks from Brave", bookmark_body)
    bookmarks_path = os.path.join(args.out_dir, "bookmarks.html")
    with open(bookmarks_path, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(bookmarks_html)
    print(f"Wrote {bookmarks_path} ({len(bookmarks_html.encode('utf-8'))} bytes)")

    # ---- history ----
    history_body = [
        "<h1>History from Brave</h1>",
        f"<p>Imported on {esc(imported_on)} from Brave. Pages are grouped by profile and day, "
        "newest first.</p>",
        '<p><a href="feather://bookmarks">Bookmarks from Brave</a> \u00b7 '
        '<a href="feather://home">Feather Lite home</a></p>',
    ]
    history_total = 0
    for profile in profiles:
        profile_dir = os.path.join(args.brave_dir, profile)
        result = read_history(profile_dir, profile)
        count = len(result["entries"])
        if count == 0:
            print(f"History {profile}: none")
            continue
        history_total += count
        label = "Profile 1 (main)" if profile == "Profile 1" else profile
        render_history_profile(history_body, label, result)
        detail = f"{count} entries"
        if result["skipped"]:
            detail += f", {result['skipped']} internal pages skipped"
        if result["undated"]:
            detail += f", {result['undated']} undated"
        if result["truncated"]:
            detail += f", {result['truncated']} older entries not listed"
        print(f"History {profile}: {detail}")

    if history_total == 0:
        history_body.append("<p>Brave's history was empty or could not be read.</p>")
    history_html = render_page("History from Brave", history_body)
    history_path = os.path.join(args.out_dir, "history.html")
    with open(history_path, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(history_html)
    print(f"Wrote {history_path} ({len(history_html.encode('utf-8'))} bytes)")

    print("")
    print("In Feather Lite open feather://bookmarks or feather://history,")
    print("or use the 'From Brave' links on the start page.")
    print("Passwords, cookies, autofill data, extensions and settings were not touched:")
    print("Feather Lite has no equivalent features and cannot use them.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
