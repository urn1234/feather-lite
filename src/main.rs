//! Feather Lite entry point: native window by default, `--dump` for headless
//! text extraction.

#![cfg_attr(all(not(debug_assertions), not(feature = "console")), windows_subsystem = "windows")]

use std::process::ExitCode;

use feather_lite::{loader, urls};

const USAGE: &str = "\
Feather Reader - a fast, tiny, reader-only browser (part of Feather Lite)

USAGE:
    FeatherReader [ADDRESS]
    FeatherReader --dump <ADDRESS>
    FeatherReader --help | --version

ADDRESS can be a URL, a domain like example.com, a local file path, or search
terms (which open a DuckDuckGo Lite search). With no address, Feather Lite
opens its start page.

OPTIONS:
    --dump <ADDRESS>   Fetch a page, print reader-mode plain text and stats, exit
    -h, --help         Show this help
    -V, --version      Show the version
";

fn main() -> ExitCode {
    let mut dump = false;
    let mut input: Option<String> = None;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("Feather Lite {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--dump" => dump = true,
            flag if flag.starts_with("--") => {
                eprintln!("error: unknown option \"{flag}\"\n\n{USAGE}");
                return ExitCode::from(2);
            }
            value => {
                if input.is_some() {
                    eprintln!("error: only one address can be given\n\n{USAGE}");
                    return ExitCode::from(2);
                }
                input = Some(value.to_string());
            }
        }
    }

    if dump {
        let Some(raw) = input else {
            eprintln!("error: --dump needs an address\n\n{USAGE}");
            return ExitCode::from(2);
        };
        let Some(url) = urls::normalize_input(&raw) else {
            eprintln!("error: empty address");
            return ExitCode::from(2);
        };
        return run_dump(&url);
    }

    launch_gui(input)
}

fn run_dump(url: &str) -> ExitCode {
    match loader::load(url) {
        Ok(loaded) => {
            let page = &loaded.page;
            println!("URL: {}", page.url);
            println!("Title: {}", page.title);
            if let Some(note) = &loaded.note {
                println!("Note: {note}");
            }
            println!("Status: {}", page.stats.status);
            println!("Load time: {} ms", page.stats.load_ms);
            println!("Source: {} bytes", page.stats.source_bytes);
            println!("Text: {} bytes ({} chars)", page.stats.text_bytes, page.stats.text_chars);
            println!("Blocks: {} | Links: {}", page.blocks.len(), page.links.len());
            println!("---");
            println!("{}", page.plain_text_dump());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn launch_gui(input: Option<String>) -> ExitCode {
    match feather_lite::ui::run(input) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("Feather Lite failed to start: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn launch_gui(_input: Option<String>) -> ExitCode {
    eprintln!("The graphical window is only available on Windows. Use --dump on this platform.");
    ExitCode::FAILURE
}
