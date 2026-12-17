//! 15-day trial enforcement for the Feather Lite browser build.
//!
//! The trial is compiled unconditionally into every `FeatherLite.exe` built
//! from this repository (there is no Cargo feature that turns it off). The
//! state is kept offline in several redundant, Windows DPAPI-protected copies
//! (registry + app-data files). Usage is accounted monotonically: moving the
//! clock forward consumes time, and moving it backward adds the rollback as
//! extra used time instead of giving time back. Removing only some of the
//! stored records therefore does not reset or extend the trial.
//!
//! Honest limits: because the trial is offline and the source is public, a
//! user with full control of the PC can still wipe every stored copy (or patch
//! the binary). This is tamper-resistant against casual resets, not a server
//! license check.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, REG_BINARY, REG_VALUE_TYPE,
};

pub const TRIAL_DAYS: u64 = 15;
pub const TRIAL_SECS: u64 = TRIAL_DAYS * 24 * 60 * 60;
pub const REPO_URL: &str = "https://github.com/urn1234/feather-lite";

const MAGIC: &[u8; 8] = b"FLTRIAL1";
const PLAIN_LEN: usize = 8 + 3 * 8;
const MAX_BLOB_LEN: usize = 16 * 1024;
const ENTROPY: &[u8] = b"FeatherLite.Trial.v1";
const REG_PATH: &str = "Software\\FeatherLite\\Trial";
const REG_VALUE: &str = "State";

/// Set once at startup; `u64::MAX` means the trial module has not run yet.
static REMAINING_SECS: AtomicU64 = AtomicU64::new(u64::MAX);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrialState {
    // When the first run happened (for display).
    start: u64,
    // Wall-clock high-water mark; rollbacks never lower it.
    last_seen: u64,
    // Monotonically accumulated trial time actually used.
    used: u64,
}

impl TrialState {
    fn fresh(now: u64) -> Self {
        Self {
            start: now,
            last_seen: now,
            used: 0,
        }
    }

    fn encode(&self) -> [u8; PLAIN_LEN] {
        let mut out = [0u8; PLAIN_LEN];
        out[..8].copy_from_slice(MAGIC);
        out[8..16].copy_from_slice(&self.start.to_le_bytes());
        out[16..24].copy_from_slice(&self.last_seen.to_le_bytes());
        out[24..32].copy_from_slice(&self.used.to_le_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != PLAIN_LEN || &bytes[..8] != MAGIC {
            return None;
        }
        let start = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        let last_seen = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        let used = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
        if last_seen < start {
            return None;
        }
        Some(Self {
            start,
            last_seen,
            used,
        })
    }

    /// Combine redundant copies without ever making the trial more lenient:
    /// earliest start, highest clock high-water mark, most time used.
    fn merge(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            last_seen: self.last_seen.max(other.last_seen),
            used: self.used.max(other.used),
        }
    }

    /// Account for the time since the last run.
    ///
    /// If the clock moved forward, that delta is consumed normally. If the
    /// clock moved backward, the rollback is charged as used time and the
    /// high-water mark is kept, so freezing or rewinding the clock cannot hold
    /// the remaining time still.
    fn advance(self, now: u64) -> Self {
        let (delta, last_seen) = if now >= self.last_seen {
            (now - self.last_seen, now)
        } else {
            (self.last_seen - now, self.last_seen)
        };
        Self {
            start: self.start,
            last_seen,
            used: self.used.saturating_add(delta),
        }
    }

    fn verdict(&self) -> Verdict {
        if self.used >= TRIAL_SECS {
            Verdict::Expired {
                started: self.start,
                used_secs: self.used,
            }
        } else {
            Verdict::Active {
                started: self.start,
                used_secs: self.used,
                remaining_secs: TRIAL_SECS - self.used,
            }
        }
    }
}

/// Result of the startup trial check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Active {
        started: u64,
        used_secs: u64,
        remaining_secs: u64,
    },
    Expired {
        started: u64,
        used_secs: u64,
    },
}

trait Store {
    fn read_blobs(&self) -> Vec<Vec<u8>>;
    fn write_blob(&mut self, blob: &[u8]);
}

fn evaluate_with<S, P, U>(store: &mut S, now: u64, protect_fn: P, unprotect_fn: U) -> Verdict
where
    S: Store,
    P: Fn(&[u8]) -> Option<Vec<u8>>,
    U: Fn(&[u8]) -> Option<Vec<u8>>,
{
    let mut merged: Option<TrialState> = None;
    for blob in store.read_blobs() {
        let Some(plain) = unprotect_fn(&blob) else {
            continue;
        };
        let Some(state) = TrialState::decode(&plain) else {
            continue;
        };
        merged = Some(match merged {
            Some(acc) => acc.merge(state),
            None => state,
        });
    }

    let base = merged.unwrap_or_else(|| TrialState::fresh(now));
    let next = base.advance(now);
    let plain = next.encode();
    match protect_fn(&plain) {
        Some(blob) => {
            store.write_blob(&blob);
            next.verdict()
        }
        // If the protected state cannot be produced, fail closed rather than
        // handing out an untracked session.
        None => Verdict::Expired {
            started: next.start,
            used_secs: TRIAL_SECS,
        },
    }
}

// ----- Windows DPAPI --------------------------------------------------------

fn entropy_blob() -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    }
}

fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let entropy = entropy_blob();
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(
            &input,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .ok()?;
        let result = if out.pbData.is_null() || out.cbData == 0 {
            None
        } else {
            Some(std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec())
        };
        if !out.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        }
        result
    }
}

fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let entropy = entropy_blob();
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .ok()?;
        let result = if out.pbData.is_null() || out.cbData == 0 {
            None
        } else {
            Some(std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec())
        };
        if !out.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        }
        result
    }
}

// ----- Windows storage ------------------------------------------------------

fn wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn registry_read() -> Option<Vec<u8>> {
    let path = wide_nul(REG_PATH);
    let value = wide_nul(REG_VALUE);
    unsafe {
        let mut hkey: HKEY = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut value_type: REG_VALUE_TYPE = 0;
        let mut len: u32 = 0;
        let mut rc = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut len,
        );
        if rc != 0
            || value_type != REG_BINARY
            || len == 0
            || len as usize > MAX_BLOB_LEN
        {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        rc = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            buf.as_mut_ptr(),
            &mut len,
        );
        RegCloseKey(hkey);
        if rc != 0 || value_type != REG_BINARY {
            return None;
        }
        buf.truncate(len as usize);
        if buf.is_empty() {
            None
        } else {
            Some(buf)
        }
    }
}

fn registry_write(blob: &[u8]) {
    let path = wide_nul(REG_PATH);
    let value = wide_nul(REG_VALUE);
    unsafe {
        let mut hkey: HKEY = 0;
        if RegCreateKeyW(HKEY_CURRENT_USER, path.as_ptr(), &mut hkey) != 0 {
            return;
        }
        let _ = RegSetValueExW(
            hkey,
            value.as_ptr(),
            0,
            REG_BINARY,
            blob.as_ptr(),
            blob.len() as u32,
        );
        RegCloseKey(hkey);
    }
}

fn file_paths() -> Vec<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("FeatherLiteLocal"));
    let mut paths = Vec::new();
    paths.push(local.join("FeatherLite").join("trial.dat"));
    if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
        paths.push(roaming.join("FeatherLite").join("trial.dat"));
    }
    // A copy inside the WebView2 profile folder survives removing the obvious
    // trial files, while wiping the whole browser profile still wipes it too.
    paths.push(
        local
            .join("FeatherLite")
            .join("WebView2")
            .join(".fltrial"),
    );
    paths
}

struct WinStore;

impl Store for WinStore {
    fn read_blobs(&self) -> Vec<Vec<u8>> {
        let mut blobs = Vec::new();
        if let Some(blob) = registry_read() {
            blobs.push(blob);
        }
        for path in file_paths() {
            if let Ok(blob) = std::fs::read(&path) {
                if !blob.is_empty() && blob.len() <= MAX_BLOB_LEN {
                    blobs.push(blob);
                }
            }
        }
        blobs
    }

    fn write_blob(&mut self, blob: &[u8]) {
        registry_write(blob);
        for path in file_paths() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, blob);
        }
    }
}

// ----- Public API -----------------------------------------------------------

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Run the startup check, persist the updated state and remember the remaining
/// time for the status bar. Call once before creating the browser window.
pub fn enforce() -> Verdict {
    let mut store = WinStore;
    let verdict = evaluate_with(&mut store, unix_now(), protect, unprotect);
    let remaining = match verdict {
        Verdict::Active { remaining_secs, .. } => remaining_secs,
        Verdict::Expired { .. } => 0,
    };
    REMAINING_SECS.store(remaining, Ordering::Relaxed);
    verdict
}

/// Remaining trial seconds if `enforce()` has run, otherwise `None`.
pub fn remaining_secs() -> Option<u64> {
    let value = REMAINING_SECS.load(Ordering::Relaxed);
    if value == u64::MAX {
        None
    } else {
        Some(value)
    }
}

/// Short status-bar label such as `Trial: 14 days left`.
pub fn trial_label(remaining_secs: u64) -> String {
    if remaining_secs == 0 {
        return "Trial expired".to_string();
    }
    if remaining_secs < 3600 {
        let mins = remaining_secs.div_ceil(60).max(1);
        return format!("Trial: {mins} min left");
    }
    if remaining_secs < 86_400 {
        let hours = remaining_secs.div_ceil(3600);
        return if hours == 1 {
            "Trial: 1 hour left".to_string()
        } else {
            format!("Trial: {hours} hours left")
        };
    }
    let days = remaining_secs.div_ceil(86_400);
    if days == 1 {
        "Trial: 1 day left".to_string()
    } else {
        format!("Trial: {days} days left")
    }
}

/// `YYYY-MM-DD` for a Unix timestamp in UTC (no external date crate needed).
pub fn format_utc_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Message shown when the trial has ended.
pub fn expired_message(started: u64, used_secs: u64) -> String {
    let used_days = used_secs / 86_400;
    let used_hours = (used_secs % 86_400) / 3600;
    format!(
        "Your {TRIAL_DAYS}-day Feather Lite trial has ended.\n\n\
Trial started: {} (UTC)\n\
Time used: {used_days} days {used_hours} hours\n\n\
Changing the system clock or deleting a single trial file does not reset or extend the trial. \
Feather Reader (FeatherReader.exe) is not time-limited.\n\n\
Source and updates: {REPO_URL}",
        format_utc_date(started)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const T0: u64 = 1_800_000_000; // 2027-01-15 08:00:00 UTC

    struct MemStore {
        copies: Vec<Option<Vec<u8>>>,
    }

    impl MemStore {
        fn new(copies: usize) -> Self {
            Self {
                copies: vec![None; copies],
            }
        }
    }

    impl Store for MemStore {
        fn read_blobs(&self) -> Vec<Vec<u8>> {
            self.copies.iter().filter_map(|c| c.clone()).collect()
        }

        fn write_blob(&mut self, blob: &[u8]) {
            for copy in &mut self.copies {
                *copy = Some(blob.to_vec());
            }
        }
    }

    fn plain_protect(plain: &[u8]) -> Option<Vec<u8>> {
        Some(plain.to_vec())
    }

    fn plain_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
        Some(blob.to_vec())
    }

    fn run(store: &mut MemStore, now: u64) -> Verdict {
        evaluate_with(store, now, plain_protect, plain_unprotect)
    }

    fn active(verdict: Verdict) -> (u64, u64, u64) {
        match verdict {
            Verdict::Active {
                started,
                used_secs,
                remaining_secs,
            } => (started, used_secs, remaining_secs),
            other => panic!("expected Active, got {other:?}"),
        }
    }

    #[test]
    fn fresh_trial_has_full_fifteen_days_and_persists_every_copy() {
        let mut store = MemStore::new(4);
        let (started, used, remaining) = active(run(&mut store, T0));
        assert_eq!(started, T0);
        assert_eq!(used, 0);
        assert_eq!(remaining, 15 * DAY);
        assert!(store.copies.iter().all(|c| c.is_some()));
    }

    #[test]
    fn trial_stays_active_just_before_fifteen_days() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        let (_, used, remaining) = active(run(&mut store, T0 + 15 * DAY - 1));
        assert_eq!(used, 15 * DAY - 1);
        assert_eq!(remaining, 1);
    }

    #[test]
    fn trial_expires_at_exactly_fifteen_days() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        let verdict = run(&mut store, T0 + 15 * DAY);
        assert!(matches!(
            verdict,
            Verdict::Expired {
                started,
                used_secs
            } if started == T0 && used_secs == 15 * DAY
        ));
    }

    #[test]
    fn clock_rollback_adds_penalty_instead_of_extending() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        let (_, used, remaining) = active(run(&mut store, T0 + 10 * DAY));
        assert_eq!(used, 10 * DAY);
        assert_eq!(remaining, 5 * DAY);

        // Set the clock two days back: the 2-day rollback is charged as used
        // time on top of the 10 days already consumed (never given back).
        let rolled_back = T0 + 8 * DAY;
        let (_, used, remaining) = active(run(&mut store, rolled_back));
        assert_eq!(used, 12 * DAY);
        assert_eq!(remaining, 3 * DAY);

        // Freezing the clock there keeps charging the same rollback per launch.
        let (_, used, remaining) = active(run(&mut store, rolled_back));
        assert_eq!(used, 14 * DAY);
        assert_eq!(remaining, DAY);
        assert!(matches!(run(&mut store, rolled_back), Verdict::Expired { .. }));
    }

    #[test]
    fn holding_a_rolled_back_clock_still_burns_time_every_launch() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        let (_, used, _) = active(run(&mut store, T0 + 14 * DAY));
        assert_eq!(used, 14 * DAY);

        let rolled_back = T0 + 14 * DAY - 1_800; // 30 minutes behind high-water mark
        let (_, first_used, first_remaining) = active(run(&mut store, rolled_back));
        assert_eq!(first_used, 14 * DAY + 1_800);
        assert_eq!(first_remaining, DAY - 1_800);
        let (_, second_used, second_remaining) = active(run(&mut store, rolled_back));
        assert_eq!(second_used, 14 * DAY + 3_600);
        assert_eq!(second_remaining, DAY - 3_600);
        assert!(second_remaining < first_remaining);
    }

    #[test]
    fn moving_clock_forward_then_back_keeps_trial_expired() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        assert!(matches!(run(&mut store, T0 + 15 * DAY), Verdict::Expired { .. }));
        assert!(matches!(run(&mut store, T0 + 1 * DAY), Verdict::Expired { .. }));
        assert!(matches!(run(&mut store, T0 + 15 * DAY - 1), Verdict::Expired { .. }));
    }

    #[test]
    fn deleting_some_copies_does_not_reset_or_extend_trial() {
        let mut store = MemStore::new(4);
        run(&mut store, T0);
        let (_, used, _) = active(run(&mut store, T0 + 10 * DAY));
        assert_eq!(used, 10 * DAY);

        // Simulate deleting three of the four stored copies.
        store.copies[0] = None;
        store.copies[1] = None;
        store.copies[3] = None;
        let (started, used, remaining) = active(run(&mut store, T0 + 10 * DAY));
        assert_eq!(started, T0);
        assert_eq!(used, 10 * DAY);
        assert_eq!(remaining, 5 * DAY);
        assert!(store.copies.iter().all(|c| c.is_some()));
    }

    #[test]
    fn deleted_copies_are_recreated_from_the_oldest_surviving_copy() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        run(&mut store, T0 + 5 * DAY);
        // Keep only the copy from the first run (stale).
        let stale = store.copies[0].clone();
        store.copies = vec![None, stale, None];
        let (_, used, remaining) = active(run(&mut store, T0 + 9 * DAY));
        assert_eq!(used, 9 * DAY);
        assert_eq!(remaining, 6 * DAY);
        assert!(store.copies.iter().all(|c| c.is_some()));
    }

    #[test]
    fn corrupt_or_forged_copies_are_ignored_when_a_valid_copy_exists() {
        let mut store = MemStore::new(3);
        run(&mut store, T0);
        run(&mut store, T0 + 7 * DAY);
        store.copies[0] = Some(b"not a dpapi blob".to_vec());
        store.copies[1] = Some(b"FLTRIAL1".to_vec());
        let (started, used, remaining) = active(run(&mut store, T0 + 7 * DAY));
        assert_eq!(started, T0);
        assert_eq!(used, 7 * DAY);
        assert_eq!(remaining, 8 * DAY);
    }

    #[test]
    fn merge_never_makes_state_more_lenient() {
        let a = TrialState {
            start: T0 + 100,
            last_seen: T0 + 500,
            used: 400,
        };
        let b = TrialState {
            start: T0,
            last_seen: T0 + 900,
            used: 800,
        };
        let merged = a.merge(b);
        assert_eq!(
            merged,
            TrialState {
                start: T0,
                last_seen: T0 + 900,
                used: 800
            }
        );
    }

    #[test]
    fn state_codec_roundtrip_and_rejects_bad_input() {
        let state = TrialState {
            start: T0,
            last_seen: T0 + 123,
            used: 45,
        };
        let encoded = state.encode();
        assert_eq!(encoded.len(), 32);
        assert_eq!(TrialState::decode(&encoded), Some(state));
        assert_eq!(TrialState::decode(&encoded[..31]), None);
        let mut bad_magic = encoded;
        bad_magic[0] = b'X';
        assert_eq!(TrialState::decode(&bad_magic), None);
        let mut backwards = encoded;
        backwards[8..16].copy_from_slice(&(T0 + 1_000).to_le_bytes());
        assert_eq!(TrialState::decode(&backwards), None);
    }

    #[test]
    fn failed_protection_fails_closed() {
        let mut store = MemStore::new(2);
        let verdict = evaluate_with(&mut store, T0, |_| None, plain_unprotect);
        assert!(matches!(verdict, Verdict::Expired { .. }));
        assert!(store.copies.iter().all(|c| c.is_none()));
    }

    #[test]
    fn dpapi_protect_roundtrip_and_tamper_detection() {
        let plain = b"FLTRIAL1 test payload";
        let blob = protect(plain).expect("DPAPI protect");
        assert_ne!(blob, plain);
        assert_eq!(unprotect(&blob), Some(plain.to_vec()));
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert_eq!(unprotect(&tampered), None);
        assert_eq!(unprotect(b"random bytes"), None);
    }

    #[test]
    fn status_labels_round_nicely() {
        assert_eq!(trial_label(15 * DAY), "Trial: 15 days left");
        assert_eq!(trial_label(14 * DAY), "Trial: 14 days left");
        assert_eq!(trial_label(14 * DAY + 1), "Trial: 15 days left");
        assert_eq!(trial_label(DAY), "Trial: 1 day left");
        assert_eq!(trial_label(DAY + 1), "Trial: 2 days left");
        assert_eq!(trial_label(3600), "Trial: 1 hour left");
        assert_eq!(trial_label(3601), "Trial: 2 hours left");
        assert_eq!(trial_label(60), "Trial: 1 min left");
        assert_eq!(trial_label(0), "Trial expired");
    }

    #[test]
    fn utc_date_formatting_matches_known_dates() {
        assert_eq!(format_utc_date(0), "1970-01-01");
        assert_eq!(format_utc_date(951_782_400), "2000-02-29");
        assert_eq!(format_utc_date(1_797_465_600), "2026-12-17");
    }

    #[test]
    fn expired_message_contains_terms_and_repo_url() {
        let message = expired_message(T0, 15 * DAY);
        assert!(message.contains("15-day Feather Lite trial has ended"));
        assert!(message.contains("2027-01-15"));
        assert!(message.contains("15 days 0 hours"));
        assert!(message.contains(REPO_URL));
        assert!(message.contains("FeatherReader.exe"));
    }
}
