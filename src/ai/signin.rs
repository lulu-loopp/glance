//! The sign-ins AI tools keep on this PC, which their accounts' plans are read by where the user gave no key of their
//! own (see `providers`): what Antigravity serves its own windows while it runs, the token Grok CLI keeps, the one the
//! Cursor app keeps, and the one Kimi Code keeps. Each is read as it is, never refreshed nor written: its own tool
//! renews it. One that has expired is none (its tool, run again, renews it).
//!
//! Where each tool keeps its sign-in follows CodexBar (https://github.com/steipete/CodexBar, MIT License, Copyright
//! (c) 2026 Peter Steinberger), its notes on each provider, and what each tool writes on this PC.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// How long before it expires a token is let go of (a reading takes a moment, and the clocks may differ).
const MARGIN_MS: u64 = 60_000;

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

/// A folder named by the environment variable `name`, where it names one.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|dir| !dir.to_string_lossy().trim().is_empty()).map(PathBuf::from)
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A moment (ms since 1970): a count of seconds (below 10^12) or of ms, or an ISO 8601 time.
fn moment(value: &Value) -> Option<u64> {
    if let Some(text) = value.as_str() {
        return match text.trim().parse::<f64>() {
            Ok(count) => moment(&Value::from(count)),
            Err(_) => super::moment(text),
        };
    }
    let count = value.as_f64().filter(|count| count.is_finite() && *count > 0.0)?;
    Some(if count < 1e12 { count * 1000.0 } else { count } as u64)
}

/// Whether a token that expires at `expires` (ms since 1970; none: not said) may be used at `now`.
fn fresh(expires: Option<u64>, now: u64) -> bool {
    expires.is_none_or(|expires| expires > now + MARGIN_MS)
}

/// What a JWT's payload says (its middle part, base64url).
fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?.trim_end_matches('=');
    // (Padded again, which the decoding wants.)
    let padded = format!("{payload}{}", "=".repeat((4 - payload.len() % 4) % 4));
    serde_json::from_slice(&crate::calendar::oauth::base64url_decoded(&padded)?).ok()
}

// Antigravity: while it runs, its language server answers on the loopback, at the port and with the token it writes
// in a file of its own, one for each server (`~/.gemini/antigravity/daemon/hub_<port>.json`).

/// The Antigravity server running here (the one last started, where several are), as "port token".
pub fn antigravity() -> Option<String> {
    let folder = home()?.join(".gemini").join("antigravity").join("daemon");
    let mut found: Vec<(std::time::SystemTime, u16, String)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("hub_"))
        .filter_map(|entry| {
            let hub = json(&entry.path())?;
            let (pid, port, token) = (hub["pid"].as_u64()? as u32, hub["httpPort"].as_u64()? as u16, hub["csrfToken"].as_str()?.to_string());
            (!token.is_empty() && runs(pid, "language_server")).then(|| (entry.metadata().and_then(|meta| meta.modified()).unwrap_or(std::time::UNIX_EPOCH), port, token))
        })
        .collect();
    found.sort_by_key(|(written, _, _)| *written);
    found.pop().map(|(_, port, token)| format!("{port} {token}"))
}

/// Whether process `pid` runs, from a program whose file's name begins `named` (a number let go of and taken again
/// by another program is not it).
#[cfg(windows)]
fn runs(pid: u32, named: &str) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
    let mut code = 0u32;
    let mut name = [0u16; 1024];
    let mut length = name.len() as u32;
    let running = unsafe { GetExitCodeProcess(process, &mut code) }.is_ok() && code == STILL_ACTIVE.0 as u32;
    let path = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(name.as_mut_ptr()), &mut length) }
        .ok()
        .map(|()| PathBuf::from(String::from_utf16_lossy(&name[..length as usize])));
    let _ = unsafe { CloseHandle(process) };
    running && path.and_then(|path| path.file_name().map(|file| file.to_string_lossy().to_ascii_lowercase())).is_some_and(|file| file.starts_with(named))
}

// Grok CLI: `grok login` keeps its tokens in `~/.grok/auth.json` (`GROK_HOME` elsewhere), one for each place it
// signed in at, keyed by that place: SuperGrok's (`https://auth.x.ai::<client>`) before the older sign-in's.

/// The token Grok CLI is signed in with here, where it has not expired at `now`.
pub fn grok(now: u64) -> Option<String> {
    let auth = json(&env_dir("GROK_HOME").or_else(|| Some(home()?.join(".grok")))?.join("auth.json"))?;
    grok_token(&auth, now)
}

fn grok_token(auth: &Value, now: u64) -> Option<String> {
    let entries = auth.as_object()?;
    let rank = |place: &str| if place.starts_with("https://auth.x.ai") { 0 } else if place.starts_with("https://accounts.x.ai") { 1 } else { 2 };
    let mut signed: Vec<(&String, &Value)> = entries.iter().filter(|(place, entry)| rank(place) < 2 && entry["key"].as_str().is_some_and(|key| !key.is_empty())).collect();
    signed.sort_by_key(|(place, _)| rank(place));
    signed.into_iter().find(|(_, entry)| fresh(moment(&entry["expires_at"]), now)).and_then(|(_, entry)| entry["key"].as_str()).map(str::to_string)
}

// The Cursor app keeps its sign-in in its state database (`%APPDATA%\Cursor\User\globalStorage\state.vscdb`, the
// `ItemTable` row `cursorAuth/accessToken`): a JWT, which says whose it is and when it expires. Since Cursor 3.27 it
// may be sealed with Electron's safe storage (`cursor-safe-storage:v1:` and base64 of what was sealed: see
// `secret::electron_unsealed`), opened with the key in Cursor's `Local State`. (Read as it was, a user signed in to
// Cursor 3.35 was told to sign in, issue #50.)

/// What a token Cursor sealed begins with.
const CURSOR_SEALED: &str = "cursor-safe-storage:v1:";

/// The token the Cursor app is signed in with here, where it has not expired at `now`.
#[cfg(windows)]
pub fn cursor(now: u64) -> Option<String> {
    let user_data = env_dir("APPDATA")?.join("Cursor");
    let database = super::sqlite::Database::read(&user_data.join("User").join("globalStorage").join("state.vscdb"))?;
    let rows = database.rows("SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken'")?;
    let token = rows.first()?.first()?.text()?;
    let token = token.trim();
    match token.strip_prefix(CURSOR_SEALED) {
        Some(sealed) => {
            let opened = crate::secret::electron_unsealed(&user_data, &crate::lyrics::base64_decoded(sealed.trim())?)?;
            cursor_token(String::from_utf8(opened).ok()?.trim(), now)
        }
        None => cursor_token(token, now),
    }
}

fn cursor_token(token: &str, now: u64) -> Option<String> {
    let claims = claims(token)?;
    claims["sub"].as_str().filter(|subject| !subject.is_empty())?;
    fresh(moment(&claims["exp"]), now).then(|| token.to_string())
}

/// The cookie cursor.com takes `token` as: the user it is of (its subject, without the provider it came through, as
/// `auth0|`), two colons, and the token.
pub fn cursor_cookie(token: &str) -> Option<String> {
    let subject = claims(token)?["sub"].as_str()?.to_string();
    let user = subject.rsplit('|').next()?;
    Some(format!("WorkosCursorSessionToken={user}%3A%3A{token}"))
}

// Kimi Code keeps its sign-in in `~/.kimi-code/credentials/kimi-code.json` (`KIMI_CODE_HOME` elsewhere): a token of a
// quarter of an hour, renewed as Kimi Code runs. Its requests carry what device sent them, as Kimi Code's do.

fn kimi_home() -> Option<PathBuf> {
    env_dir("KIMI_CODE_HOME").or_else(|| Some(home()?.join(".kimi-code")))
}

/// The token Kimi Code is signed in with here, where it has not expired at `now` (and Kimi Code signed in to Kimi's
/// service in mainland China, which the token is good for alone).
pub fn kimi(now: u64) -> Option<String> {
    let home = kimi_home()?;
    let region = std::fs::read_to_string(home.join("region")).unwrap_or_default();
    if !region.trim().is_empty() && region.trim() != "mainland-cn" {
        return None;
    }
    kimi_token(&json(&home.join("credentials").join("kimi-code.json"))?, now)
}

fn kimi_token(credentials: &Value, now: u64) -> Option<String> {
    let token = credentials["access_token"].as_str().filter(|token| !token.is_empty())?;
    fresh(moment(&credentials["expires_at"]), now).then(|| token.to_string())
}

/// The headers Kimi Code's requests say what device sent them by: its platform, the device's id it keeps, the PC's
/// name, model and Windows' version.
pub fn kimi_device() -> Vec<(&'static str, String)> {
    let id = kimi_home().and_then(|home| std::fs::read_to_string(home.join("device_id")).ok()).map(|id| id.trim().to_string()).unwrap_or_default();
    let ascii = |text: String| text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>();
    let name = ascii(std::env::var("COMPUTERNAME").unwrap_or_default());
    // (As Node tells Windows' release: 10.0 and its build.)
    let version = format!("10.0.{}", crate::metrics::reg_string(windows::core::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), windows::core::w!("CurrentBuild")));
    let mut headers = vec![("X-Msh-Platform", "kimi_code_cli".to_string()), ("X-Msh-Device-Name", name), ("X-Msh-Device-Model", format!("Windows {version} x64")), ("X-Msh-Os-Version", version)];
    if !id.is_empty() {
        headers.push(("X-Msh-Device-Id", ascii(id)));
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_796_000_000_000;

    /// Grok CLI's SuperGrok token before its older sign-in's, an expired one passed over, expiry said in seconds,
    /// in ms or as a time.
    #[test]
    fn grok_clis_token_is_the_supergrok_one_unexpired() {
        let auth = json!({
            "https://accounts.x.ai/sign-in": { "key": "old", "expires_at": (NOW / 1000 + 3600) },
            "https://auth.x.ai::client": { "key": "super", "expires_at": "2030-01-01T00:00:00Z" },
        });
        assert_eq!(grok_token(&auth, NOW).as_deref(), Some("super"));
        let expired = json!({
            "https://auth.x.ai::client": { "key": "super", "expires_at": NOW - 1 },
            "https://accounts.x.ai/sign-in": { "key": "old", "expires_at": NOW + 3_600_000 },
        });
        assert_eq!(grok_token(&expired, NOW).as_deref(), Some("old"));
        assert_eq!(grok_token(&json!({ "elsewhere": { "key": "x" } }), NOW), None);
    }

    /// Cursor's token is taken while it has more than a minute left, and goes as a cookie of the user it is of.
    #[test]
    fn cursors_token_is_taken_while_unexpired_and_sent_as_its_cookie() {
        let jwt = |claims: Value| format!("e30.{}.sig", crate::calendar::oauth::base64url(claims.to_string().as_bytes()));
        let token = jwt(json!({ "sub": "auth0|user_01ABC", "exp": NOW / 1000 + 3600 }));
        assert_eq!(cursor_token(&token, NOW).as_deref(), Some(token.as_str()));
        assert_eq!(cursor_cookie(&token), Some(format!("WorkosCursorSessionToken=user_01ABC%3A%3A{token}")));
        assert_eq!(cursor_token(&jwt(json!({ "sub": "u", "exp": NOW / 1000 + 30 })), NOW), None);
        assert_eq!(cursor_token("not a token", NOW), None);
    }

    /// Kimi Code's token while it has not expired (its quarter of an hour, in seconds).
    #[test]
    fn kimi_codes_token_is_taken_while_unexpired() {
        assert_eq!(kimi_token(&json!({ "access_token": "t", "expires_at": NOW / 1000 + 600 }), NOW).as_deref(), Some("t"));
        assert_eq!(kimi_token(&json!({ "access_token": "t", "expires_at": NOW / 1000 - 1 }), NOW), None);
        assert_eq!(kimi_token(&json!({ "access_token": "" }), NOW), None);
    }
}
