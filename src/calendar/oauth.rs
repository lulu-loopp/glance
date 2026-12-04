//! Signing in to a Google or Microsoft account for its calendars, as an app on the user's own PC signs in (OAuth 2.0
//! for native apps, RFC 8252): the provider's sign-in page opened in the default browser, its answer taken on an
//! address of this PC's own (a listener on the loopback, bound before the browser opens), the code it gives changed
//! for tokens with a proof only this attempt holds (PKCE, RFC 7636). Glance never sees the password.
//!
//! The tokens are the account's alone and are kept protected (see `account`). Nothing here writes an address with its
//! query, a code or a token to the journal.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::ui::text::Lang;

/// Whether a Google account may be connected: Glance's app with Google is in testing till Google has verified it, and
/// only its test users may sign in (others were turned away by Google's page). Accounts connected before are kept and
/// read. Till then a Google calendar is subscribed to by its secret address (see `settings_window::subscribe_said`).
pub const GOOGLE_OPEN: bool = false;

/// Whose account it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Google,
    Microsoft,
}

/// Glance's own registrations with each provider (an installed app's: these name the app, they are no secret of the
/// user's). Google gives an installed app a "secret" too, and says it is not one: it is sent as Google asks. Google's
/// are given when Glance is built (`GLANCE_GOOGLE_CLIENT`, `GLANCE_GOOGLE_SECRET`, which `scripts\release.ps1` asks
/// for) and kept out of the source, where anyone could use them as Glance: a build without them signs in to no Google
/// account.
const GOOGLE: Option<(&str, &str)> = match (option_env!("GLANCE_GOOGLE_CLIENT"), option_env!("GLANCE_GOOGLE_SECRET")) {
    (Some(client), Some(secret)) => Some((client, secret)),
    _ => None,
};
const MICROSOFT_CLIENT: &str = "66ba30d4-781b-43d3-87b8-3c4bd53cf0e4";

/// What Glance asks to be allowed (besides who the user is): Google, the list of the user's calendars and their events
/// (read and written), Microsoft, the user's calendars (read and written) for as long as the user does not take it
/// back.
const GOOGLE_CALENDARS: &str = "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
const GOOGLE_EVENTS: &str = "https://www.googleapis.com/auth/calendar.events";
const MICROSOFT_CALENDARS: &str = "https://graph.microsoft.com/Calendars.ReadWrite";

impl Provider {
    /// Glance's client with `self`, where this build has one.
    fn client(self) -> Option<&'static str> {
        match self {
            Provider::Google => GOOGLE.map(|(client, _)| client),
            Provider::Microsoft => Some(MICROSOFT_CLIENT),
        }
    }

    fn authorize(self) -> &'static str {
        match self {
            Provider::Google => "https://accounts.google.com/o/oauth2/v2/auth",
            Provider::Microsoft => "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        }
    }

    fn token(self) -> &'static str {
        match self {
            Provider::Google => "https://oauth2.googleapis.com/token",
            Provider::Microsoft => "https://login.microsoftonline.com/common/oauth2/v2.0/token",
        }
    }

    fn scope(self) -> String {
        match self {
            Provider::Google => format!("openid email {GOOGLE_CALENDARS} {GOOGLE_EVENTS}"),
            Provider::Microsoft => format!("openid profile offline_access {MICROSOFT_CALENDARS}"),
        }
    }

    /// The address the provider sends the browser back to, on `port` (its path `/`): Google takes the loopback's own address, Microsoft
    /// the name `localhost` it was registered with (any port matching it).
    fn redirect(self, port: u16) -> String {
        match self {
            Provider::Google => format!("http://127.0.0.1:{port}/"),
            Provider::Microsoft => format!("http://localhost:{port}"),
        }
    }

    /// Its name, as the user knows it.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Google => "Google",
            Provider::Microsoft => "Outlook",
        }
    }
}

/// What a sign-in or a refresh gave: a token calls are made with, until `expires`, the token later ones are had with
/// (none: the one held stays), and who signed in (from the ID token, on a sign-in).
#[derive(Clone, PartialEq, Debug)]
pub struct Tokens {
    pub access: String,
    pub expires: Instant,
    pub refresh: Option<String>,
    pub who: Option<Who>,
}

/// Who signed in: the provider's own lasting name for the account (Google `iss` + `sub`, Microsoft `tid` + `oid`), and
/// the address the user knows it by (a label only).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Who {
    pub id: String,
    pub email: String,
}

/// Why a sign-in or a refresh came to nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Why {
    /// The user cancelled it, or it waited too long.
    Cancelled,
    TimedOut,
    /// The user did not allow Glance (or did not allow all it asked).
    Refused,
    /// The account must sign in again: its permission was taken back, or ran out.
    SignInAgain,
    /// The provider was not reached.
    Unreached,
    /// The browser could not be sent back here.
    NoListener,
    /// The provider answered in a way not understood (its status).
    Answer(u32),
    /// What the sign-in gave could not be kept on this PC.
    Unkept,
    /// This build of Glance was made without its registration with the provider.
    NotBuiltIn,
}

impl Why {
    pub fn said(&self, lang: Lang) -> String {
        let zh = lang == Lang::Zh;
        match self {
            Why::Cancelled => if zh { "已取消" } else { "Cancelled" }.into(),
            Why::TimedOut => if zh { "等待授权超时" } else { "Timed out waiting for authorization" }.into(),
            Why::Refused => if zh { "未获得读写日历的权限" } else { "Permission to read and write calendars was not granted" }.into(),
            Why::SignInAgain => if zh { "需要重新登录" } else { "Sign in again" }.into(),
            Why::Unreached => if zh { "无法连接到服务器" } else { "Cannot connect to the server" }.into(),
            Why::NoListener => if zh { "无法接收登录结果" } else { "Cannot receive the sign-in result" }.into(),
            Why::Answer(status) => if zh { format!("服务器返回错误 {status}") } else { format!("The server returned error {status}") },
            Why::Unkept => if zh { "无法保存登录信息" } else { "Couldn't save the sign-in" }.into(),
            Why::NotBuiltIn => if zh { "此版本的 Glance 不支持登录该账号" } else { "This build of Glance cannot sign in to this account" }.into(),
        }
    }
}

/// How long the browser is waited for.
const DEADLINE: Duration = Duration::from_secs(5 * 60);
/// How long one of its requests may take to be read, and how large it may be.
const READ: Duration = Duration::from_secs(5);
const MOST_ASKED: usize = 16 << 10;
/// How large a token's answer may be.
const MOST_TOKEN: usize = 64 << 10;

/// `count` random bytes, from the system's own source.
pub fn random(count: usize) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = vec![0u8; count];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().expect("the system's random numbers");
    bytes
}

/// `bytes` in base64url without padding (RFC 4648 §5), as PKCE and tokens write them.
pub fn base64url(bytes: &[u8]) -> String {
    crate::diagnostics::base64(bytes).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

pub(crate) fn base64url_decoded(text: &str) -> Option<Vec<u8>> {
    crate::lyrics::base64_decoded(&text.replace('-', "+").replace('_', "/"))
}

/// `text` as it is written in an address's query or a form (RFC 3986's unreserved characters as they are, every other
/// byte as `%XX`).
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What `text`, written in a query (`%XX` and `+` for a space), says.
fn unescaped(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escape = bytes.get(at + 1..at + 3).filter(|hex| bytes[at] == b'%' && hex.iter().all(u8::is_ascii_hexdigit)).and_then(|hex| std::str::from_utf8(hex).ok()).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], escape) {
            (_, Some(byte)) => {
                out.push(byte);
                at += 3;
                continue;
            }
            (b'+', None) => out.push(b' '),
            (byte, None) => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The pairs of a query (`a=1&b=2`), read.
fn query_of(query: &str) -> Vec<(String, String)> {
    query.split('&').filter(|pair| !pair.is_empty()).map(|pair| pair.split_once('=').unwrap_or((pair, ""))).map(|(name, value)| (unescaped(name), unescaped(value))).collect()
}

/// A form's body (`a=1&b=2`), its values escaped.
fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(name, value)| format!("{name}={}", escaped(value))).collect::<Vec<_>>().join("&")
}

/// One sign-in: its proof (PKCE's verifier) and what it is told apart by (its state), made anew each time.
struct Attempt {
    verifier: String,
    state: String,
}

impl Attempt {
    fn new() -> Attempt {
        Attempt { verifier: base64url(&random(32)), state: base64url(&random(16)) }
    }

    /// The verifier's challenge (S256: its SHA-256, in base64url).
    fn challenge(&self) -> String {
        base64url(&crate::serif::sha256(self.verifier.as_bytes()).expect("SHA-256"))
    }
}

/// The address the browser is sent to, to sign in to `provider` for `attempt`, coming back to `redirect`.
fn sign_in_address(provider: Provider, client: &str, attempt: &Attempt, redirect: &str) -> String {
    let mut pairs = vec![
        ("client_id", client.to_string()),
        ("response_type", "code".into()),
        ("redirect_uri", redirect.into()),
        ("scope", provider.scope()),
        ("state", attempt.state.clone()),
        ("code_challenge", attempt.challenge()),
        ("code_challenge_method", "S256".into()),
    ];
    match provider {
        // (A refresh token given each time, and each scope asked for shown to be allowed or not.)
        Provider::Google => pairs.extend([("access_type", "offline".into()), ("prompt", "consent".into()), ("include_granted_scopes", "false".into())]),
        Provider::Microsoft => pairs.push(("prompt", "select_account".into())),
    }
    let query: Vec<String> = pairs.iter().map(|(name, value)| format!("{name}={}", escaped(value))).collect();
    format!("{}?{}", provider.authorize(), query.join("&"))
}

/// What the browser brought back.
#[derive(PartialEq, Debug)]
enum Back {
    /// The code to be changed for tokens.
    Code(String),
    /// The provider's refusal (the user's, mostly: `access_denied`).
    Refused,
}

/// What a request the listener read is to the sign-in `state` waits for: its answer, or none (another's, or a stray
/// request: answered and passed over). The path must be the redirect's (`/`).
fn back_of(request: &str, state: &str) -> Option<Back> {
    let line = request.lines().next()?;
    let mut words = line.split(' ');
    let (method, target) = (words.next()?, words.next()?);
    if method != "GET" {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/" {
        return None;
    }
    let pairs = query_of(query);
    let get = |name: &str| pairs.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str());
    if get("state") != Some(state) {
        return None;
    }
    match (get("code"), get("error")) {
        (Some(code), None) if !code.is_empty() => Some(Back::Code(code.to_string())),
        (_, Some(_)) => Some(Back::Refused),
        _ => None,
    }
}

/// The page the browser shows as it comes back: whether it is done, in the user's language.
fn page(done: bool, lang: Lang) -> String {
    let (title, line) = match done {
        true => (lang.pick("已完成授权", "Authorization complete"), lang.pick("可以关闭此页面，回到 Glance 查看连接结果。", "You can close this page and return to Glance to see the result.")),
        false => (lang.pick("未连接", "Not connected"), lang.pick("Glance 未获得授权。可以关闭此页面。", "Glance was not authorized. You can close this page.")),
    };
    let body = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title><style>body{{font:16px 'Segoe UI','Microsoft YaHei UI',sans-serif;background:#1c1c1e;color:#f2f2f2;display:flex;align-items:center;justify-content:center;height:100vh;margin:0}}h1{{font-size:22px;font-weight:600;margin:0 0 8px}}p{{margin:0;color:#b8b8bc}}</style></head><body><div><h1>{title}</h1><p>{line}</p></div></body></html>"
    );
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// What a connection to the listener asked (its request's head), read within `READ` and `MOST_ASKED`.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(READ)).ok()?;
    let mut asked = Vec::new();
    let mut chunk = [0u8; 2048];
    let began = Instant::now();
    while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
        if asked.len() > MOST_ASKED || began.elapsed() > READ {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(read) => asked.extend_from_slice(&chunk[..read]),
        }
    }
    String::from_utf8(asked).ok()
}

/// A listener on the loopback, on a port the system gives: on 127.0.0.1, and on [::1] at the same port where it can
/// be (a browser may take `localhost` to either).
struct Listener {
    listeners: Vec<TcpListener>,
    port: u16,
}

impl Listener {
    fn bind() -> Option<Listener> {
        let four = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = four.local_addr().ok()?.port();
        let mut listeners = vec![four];
        if let Ok(six) = TcpListener::bind(("::1", port)) {
            listeners.push(six);
        }
        for listener in &listeners {
            listener.set_nonblocking(true).ok()?;
        }
        Some(Listener { listeners, port })
    }

    /// The code the browser brings back for `state`, waited for till `DEADLINE` or `cancel`.
    fn wait(&self, state: &str, cancel: &AtomicBool, lang: Lang) -> Result<String, Why> {
        let began = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Why::Cancelled);
            }
            if began.elapsed() > DEADLINE {
                return Err(Why::TimedOut);
            }
            let mut came = false;
            for listener in &self.listeners {
                let Ok((mut stream, _)) = listener.accept() else { continue };
                came = true;
                let back = read_request(&mut stream).and_then(|asked| back_of(&asked, state));
                match back {
                    Some(Back::Code(code)) => {
                        let _ = stream.write_all(page(true, lang).as_bytes());
                        return Ok(code);
                    }
                    Some(Back::Refused) => {
                        let _ = stream.write_all(page(false, lang).as_bytes());
                        return Err(Why::Refused);
                    }
                    // (Another's, or a stray request such as a favicon's: answered, and passed over.)
                    None => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
            if !came {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The token endpoint's answer.
#[derive(Deserialize)]
struct Answer {
    access_token: Option<String>,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
    error: Option<String>,
}

/// What the token endpoint of `provider` answered `pairs` (the client's own besides).
fn ask_token(provider: Provider, pairs: &[(&str, &str)]) -> Result<Answer, Why> {
    let mut all: Vec<(&str, &str)> = vec![("client_id", provider.client().ok_or(Why::NotBuiltIn)?)];
    if let (Provider::Google, Some((_, secret))) = (provider, GOOGLE) {
        all.push(("client_secret", secret));
    }
    all.extend_from_slice(pairs);
    let body = form(&all);
    let request = crate::net::Request {
        method: "POST",
        url: provider.token(),
        headers: &[("Content-Type", "application/x-www-form-urlencoded"), ("Accept", "application/json")],
        body: Some(body.as_bytes()),
        most: MOST_TOKEN,
        redirects: crate::net::Redirects::Never,
    };
    let answer = crate::net::call(&request).map_err(|_| Why::Unreached)?;
    let read: Answer = serde_json::from_slice(&answer.body).map_err(|_| Why::Answer(answer.status))?;
    match (answer.status, read.error.as_deref()) {
        (200, None) if read.access_token.is_some() => Ok(read),
        // The permission taken back, run out, or wanting the user (a consent, a second factor): sign in again.
        (_, Some("invalid_grant" | "interaction_required" | "consent_required" | "login_required" | "unauthorized_client")) => Err(Why::SignInAgain),
        (status, _) => Err(Why::Answer(status)),
    }
}

/// Who the ID token `token` names, where it was given to Glance's own client of `provider` (`client`). (It came straight from the
/// provider's token endpoint over TLS, so its issuer is the provider's: OpenID Connect Core 3.1.3.7 lets TLS stand for
/// its signature.)
fn who_of(provider: Provider, client: &str, token: &str) -> Option<Who> {
    let payload = token.split('.').nth(1)?;
    let claims: serde_json::Value = serde_json::from_slice(&base64url_decoded(payload)?).ok()?;
    let text = |name: &str| claims.get(name).and_then(|value| value.as_str()).map(str::to_string);
    let audience_ours = match claims.get("aud") {
        Some(serde_json::Value::String(aud)) => aud == client,
        Some(serde_json::Value::Array(auds)) => auds.iter().any(|aud| aud.as_str() == Some(client)),
        _ => false,
    };
    if !audience_ours {
        return None;
    }
    match provider {
        Provider::Google => {
            let issuer = text("iss")?;
            (issuer == "https://accounts.google.com" || issuer == "accounts.google.com").then_some(())?;
            Some(Who { id: format!("google:{}", text("sub")?), email: text("email").unwrap_or_default() })
        }
        Provider::Microsoft => {
            let email = text("preferred_username").or_else(|| text("email")).unwrap_or_default();
            Some(Who { id: format!("microsoft:{}:{}", text("tid")?, text("oid")?), email })
        }
    }
}

/// Whether every scope Glance needs of `provider` is among those `granted` (Google lets the user leave some out).
fn all_granted(provider: Provider, granted: Option<&str>) -> bool {
    match provider {
        Provider::Google => {
            let granted: Vec<&str> = granted.unwrap_or_default().split(' ').collect();
            [GOOGLE_CALENDARS, GOOGLE_EVENTS].iter().all(|scope| granted.contains(scope))
        }
        // (Microsoft gives what was asked or nothing: its scopes come back named in its own way.)
        Provider::Microsoft => granted.is_none_or(|granted| granted.to_ascii_lowercase().contains("calendars.readwrite")),
    }
}

/// `provider` signed in to in the default browser: its tokens and who signed in. Waits for the browser (`opened`
/// told once the sign-in page is opened, with its address, to be opened again), till `cancel`.
pub fn sign_in(provider: Provider, cancel: &AtomicBool, opened: impl FnOnce(String)) -> Result<Tokens, Why> {
    let client = provider.client().ok_or(Why::NotBuiltIn)?;
    let listener = Listener::bind().ok_or(Why::NoListener)?;
    let attempt = Attempt::new();
    let redirect = provider.redirect(listener.port);
    let address = sign_in_address(provider, client, &attempt, &redirect);
    crate::folders::open(address.clone());
    opened(address);
    let code = listener.wait(&attempt.state, cancel, crate::update::language())?;
    drop(listener);
    let answer = ask_token(provider, &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("code_verifier", &attempt.verifier)])?;
    // (Cancelled while the token was asked for: nothing taken from it.)
    if cancel.load(Ordering::Relaxed) {
        return Err(Why::Cancelled);
    }
    if !all_granted(provider, answer.scope.as_deref()) {
        return Err(Why::Refused);
    }
    let who = answer.id_token.as_deref().and_then(|token| who_of(provider, client, token)).ok_or(Why::Answer(200))?;
    let refresh = answer.refresh_token.ok_or(Why::Answer(200))?;
    Ok(Tokens { access: answer.access_token.unwrap_or_default(), expires: expiry(answer.expires_in), refresh: Some(refresh), who: Some(who) })
}

/// A token for calls had anew with `refresh` (a refresh token of `provider`'s).
pub fn refresh(provider: Provider, refresh: &str) -> Result<Tokens, Why> {
    let mut pairs = vec![("grant_type", "refresh_token"), ("refresh_token", refresh)];
    let scope = provider.scope();
    if provider == Provider::Microsoft {
        pairs.push(("scope", &scope));
    }
    let answer = ask_token(provider, &pairs)?;
    Ok(Tokens { access: answer.access_token.unwrap_or_default(), expires: expiry(answer.expires_in), refresh: answer.refresh_token, who: None })
}

/// The refresh token `refresh` of a Google account taken back, as it is disconnected (what Google answers does not
/// matter: the token is let go of here all the same). Microsoft has no such call for a public client.
pub fn revoke(provider: Provider, refresh: &str) {
    if provider != Provider::Google {
        return;
    }
    let body = form(&[("token", refresh)]);
    let request = crate::net::Request {
        method: "POST",
        url: "https://oauth2.googleapis.com/revoke",
        headers: &[("Content-Type", "application/x-www-form-urlencoded")],
        body: Some(body.as_bytes()),
        most: MOST_TOKEN,
        redirects: crate::net::Redirects::Never,
    };
    let _ = crate::net::call(&request);
}

/// When a token given to last `seconds` runs out, a minute early.
fn expiry(seconds: Option<u64>) -> Instant {
    Instant::now() + Duration::from_secs(seconds.unwrap_or(3600).saturating_sub(60))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PKCE's S256 challenge is as RFC 7636's own example has it.
    #[test]
    fn the_challenge_is_as_rfc_7636_has_it() {
        let attempt = Attempt { verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(), state: String::new() };
        assert_eq!(attempt.challenge(), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let made = Attempt::new();
        assert_eq!(made.verifier.len(), 43);
        assert!(made.verifier.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_ne!(made.state, Attempt::new().state);
    }

    #[test]
    fn a_query_is_escaped_and_read_back() {
        assert_eq!(escaped("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        assert_eq!(unescaped("a%20b%2Fc+d%3D%C3%A9%"), "a b/c d=é%");
        assert_eq!(unescaped("%zz%4"), "%zz%4");
        assert_eq!(query_of("code=4%2F0Ab&state=x&scope=a+b&"), vec![("code".into(), "4/0Ab".into()), ("state".into(), "x".into()), ("scope".into(), "a b".into())]);
    }

    /// The browser's return is taken only as the sign-in's own: its path, its state. Anything else is passed over.
    #[test]
    fn only_the_sign_in_s_own_return_is_taken() {
        let state = "s1";
        assert_eq!(back_of("GET /?state=s1&code=4%2Fabc&scope=x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n", state), Some(Back::Code("4/abc".into())));
        assert_eq!(back_of("GET /?error=access_denied&state=s1 HTTP/1.1\r\n\r\n", state), Some(Back::Refused));
        assert_eq!(back_of("GET /?state=s2&code=abc HTTP/1.1\r\n\r\n", state), None);
        assert_eq!(back_of("GET /?code=abc HTTP/1.1\r\n\r\n", state), None);
        assert_eq!(back_of("GET /favicon.ico HTTP/1.1\r\n\r\n", state), None);
        assert_eq!(back_of("GET /x?state=s1&code=abc HTTP/1.1\r\n\r\n", state), None);
        assert_eq!(back_of("POST /?state=s1&code=abc HTTP/1.1\r\n\r\n", state), None);
        assert_eq!(back_of("GET /?state=s1&code= HTTP/1.1\r\n\r\n", state), None);
    }

    #[test]
    fn the_sign_in_address_asks_what_glance_needs_with_its_proof() {
        let attempt = Attempt { verifier: "v".repeat(43), state: "st".into() };
        let google = sign_in_address(Provider::Google, "test-client", &attempt, "http://127.0.0.1:5000/");
        assert!(google.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=test-client&"));
        for part in ["redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2F", "code_challenge_method=S256", "state=st", "access_type=offline", "calendar.events", "calendar.calendarlist.readonly"] {
            assert!(google.contains(part), "{part}");
        }
        let microsoft = sign_in_address(Provider::Microsoft, MICROSOFT_CLIENT, &attempt, &Provider::Microsoft.redirect(5000));
        for part in ["client_id=66ba30d4-", "redirect_uri=http%3A%2F%2Flocalhost%3A5000&", "offline_access", "Calendars.ReadWrite"] {
            assert!(microsoft.contains(part), "{part}");
        }
    }

    fn token_of(claims: &str) -> String {
        format!("{}.{}.sig", base64url(b"{\"alg\":\"RS256\"}"), base64url(claims.as_bytes()))
    }

    /// Who signed in is read from the ID token, where it was given to Glance's own client: Google's by its subject,
    /// Microsoft's by its tenant and object id, the address a label beside.
    #[test]
    fn who_signed_in_is_read_from_the_id_token_given_to_glance() {
        let google = token_of(&format!("{{\"iss\":\"https://accounts.google.com\",\"aud\":\"test-client\",\"sub\":\"1077\",\"email\":\"a@gmail.com\"}}"));
        assert_eq!(who_of(Provider::Google, "test-client", &google), Some(Who { id: "google:1077".into(), email: "a@gmail.com".into() }));
        let elsewhere = token_of("{\"iss\":\"https://accounts.google.com\",\"aud\":\"another\",\"sub\":\"1077\"}");
        assert_eq!(who_of(Provider::Google, "test-client", &elsewhere), None);
        let forged = token_of(&format!("{{\"iss\":\"https://evil.example\",\"aud\":\"test-client\",\"sub\":\"1077\"}}"));
        assert_eq!(who_of(Provider::Google, "test-client", &forged), None);
        let microsoft = token_of(&format!("{{\"aud\":\"{MICROSOFT_CLIENT}\",\"tid\":\"9188\",\"oid\":\"00-1\",\"preferred_username\":\"a@outlook.com\"}}"));
        assert_eq!(who_of(Provider::Microsoft, MICROSOFT_CLIENT, &microsoft), Some(Who { id: "microsoft:9188:00-1".into(), email: "a@outlook.com".into() }));
        assert_eq!(who_of(Provider::Microsoft, MICROSOFT_CLIENT, "not a token"), None);
    }

    #[test]
    fn a_google_sign_in_without_the_calendars_allowed_is_refused() {
        assert!(all_granted(Provider::Google, Some(&format!("openid {GOOGLE_EVENTS} https://www.googleapis.com/auth/userinfo.email {GOOGLE_CALENDARS}"))));
        assert!(!all_granted(Provider::Google, Some(&format!("openid {GOOGLE_CALENDARS}"))));
        assert!(!all_granted(Provider::Google, None));
        assert!(all_granted(Provider::Microsoft, Some("https://graph.microsoft.com/Calendars.ReadWrite openid")));
        assert!(!all_granted(Provider::Microsoft, Some("openid profile")));
    }

    /// Against the real provider (run by hand, with the owner's leave): signed in to as the address written to the file
    /// `GLANCE_LIVE_ADDRESS_FILE` is opened, for `GLANCE_LIVE_PROVIDER` (google or microsoft). Its calendars listed and
    /// the primary one read whole then by its cursor, a test event made, changed and taken away in it (each seen by
    /// the next reading), the token refreshed, and Google's taken back. Says counts only, never what an event says.
    #[test]
    #[ignore]
    fn live_sign_in_read_and_write() {
        use crate::calendar::{google, outlook, remote, values};
        let provider = match std::env::var("GLANCE_LIVE_PROVIDER").as_deref() {
            Ok("microsoft") => Provider::Microsoft,
            _ => Provider::Google,
        };
        let client = provider.client().expect("built with the provider's registration");
        let listener = Listener::bind().unwrap();
        let attempt = Attempt::new();
        let redirect = provider.redirect(listener.port);
        std::fs::write(std::env::var("GLANCE_LIVE_ADDRESS_FILE").unwrap(), sign_in_address(provider, client, &attempt, &redirect)).unwrap();
        let code = listener.wait(&attempt.state, &AtomicBool::new(false), Lang::Zh).unwrap();
        let answer = ask_token(provider, &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("code_verifier", &attempt.verifier)]).unwrap();
        assert!(all_granted(provider, answer.scope.as_deref()), "scopes granted");
        let who = who_of(provider, client, answer.id_token.as_deref().unwrap()).unwrap();
        println!("signed in: id kind {}, email given {}", who.id.split(':').next().unwrap(), !who.email.is_empty());
        let token = answer.access_token.unwrap();
        let refresh_token = answer.refresh_token.expect("a refresh token");

        let listed = match provider {
            Provider::Google => google::calendars(&token).unwrap(),
            Provider::Microsoft => outlook::calendars(&token).unwrap(),
        };
        println!("calendars: {}, writable {}, primary {}", listed.len(), listed.iter().filter(|c| c.writable).count(), listed.iter().filter(|c| c.primary).count());
        let primary = listed.iter().find(|c| c.primary).expect("a primary calendar").id.clone();
        let today = crate::todo::Day::today();
        let (from, to) = (today.plus(-60), today.plus(400));
        // One reading: whole (no cursor) or by its cursor, what changed taken into `events`. The next cursor.
        let read = |cursor: Option<&str>, events: &mut std::collections::BTreeMap<String, serde_json::Value>| -> Result<Option<String>, remote::Failure> {
            match provider {
                Provider::Google => {
                    let got = google::read(&token, &primary, cursor, from, to)?;
                    let changed = got.events.len();
                    google::take(events, got.events);
                    println!("read {}: {changed} changed, {} kept", if cursor.is_some() { "by cursor" } else { "whole" }, events.len());
                    Ok(Some(got.cursor))
                }
                Provider::Microsoft => {
                    let got = outlook::read(&token, &primary, cursor, from, to)?;
                    let changed = got.events.len();
                    outlook::take(events, got.events, got.whole);
                    println!("read {}: {changed} changed, {} kept, delta {}", if cursor.is_some() { "by cursor" } else { "whole" }, events.len(), got.cursor.is_some());
                    Ok(got.cursor)
                }
            }
        };
        // By the cursor, else (gone) whole again, as an account's thread does.
        let mut gone = 0;
        let mut go_on = |cursor: Option<String>, events: &mut std::collections::BTreeMap<String, serde_json::Value>| -> Option<String> {
            match read(cursor.as_deref(), events) {
                Err(remote::Failure::Gone) => {
                    gone += 1;
                    println!("cursor gone: read whole again");
                    events.clear();
                    read(None, events).unwrap()
                }
                got => got.unwrap(),
            }
        };
        let mut events = std::collections::BTreeMap::new();
        let mut cursor = read(None, &mut events).unwrap();
        let event_of = |event: &serde_json::Value| match provider {
            Provider::Google => google::vevent(event),
            Provider::Microsoft => outlook::vevent(event, None),
        };
        let send = |before: Option<&crate::calendar::ics::Component>, after: Option<&crate::calendar::ics::Component>, uid: &str| match provider {
            Provider::Google => google::send(&token, &primary, uid, before, after),
            Provider::Microsoft => outlook::send(&token, &primary, uid, before, after),
        };
        // What an earlier run left (its title is this test's own): taken away first.
        let left: Vec<(String, crate::calendar::ics::Component)> = events.iter().filter_map(|(id, event)| event_of(event).filter(|e| e.text("SUMMARY").is_some_and(|t| t.starts_with("Glance 测试"))).map(|e| (id.clone(), e))).collect();
        for (id, event) in &left {
            send(Some(event), None, id).unwrap();
        }
        println!("left by an earlier run, taken away: {}", left.len());
        if !left.is_empty() {
            cursor = go_on(cursor, &mut events);
        }
        let calendar = match provider {
            Provider::Google => google::calendar_of(&events),
            Provider::Microsoft => outlook::calendar_of(&events, &Default::default()),
        };
        println!("records told: {}", crate::calendar::events::records(&calendar).len());
        cursor = go_on(cursor, &mut events);
        // (Google: a cursor of a reading without time bounds, to compare with the window's.)
        let unbounded = (provider == Provider::Google).then(|| {
            let url = format!("https://www.googleapis.com/calendar/v3/calendars/{}/events?maxResults=2500&showDeleted=true&singleEvents=false", escaped(&primary));
            let mut page = url.clone();
            loop {
                let (_, json) = remote::call(&token, &remote::Call::get(&page)).unwrap();
                if let Some(next) = remote::text(&json, "nextPageToken") {
                    page = format!("{url}&pageToken={}", escaped(next));
                    continue;
                }
                break remote::text(&json, "nextSyncToken").unwrap().to_string();
            }
        });

        // A test event tomorrow 10:00 to 11:00 here, changed to 11:00 to 12:00 and renamed, then taken away.
        let here = crate::calendar::zone::windows_zones::this_pc_name();
        let tomorrow = today.plus(1);
        let at = |hour: i64| values::Moment::Zoned(values::wall(tomorrow, hour * 3600), here.clone());
        let uid = match provider {
            Provider::Google => remote::new_id(16),
            Provider::Microsoft => format!("glance-live-{}", remote::new_id(8)),
        };
        let mut event = crate::calendar::edit::new_event(&uid, "Glance 测试", crate::calendar::events::When::Floating { start: 0, end: 0 });
        crate::calendar::local::set(&mut event, "DTSTART", Some(values::written("DTSTART", &at(10))));
        crate::calendar::local::set(&mut event, "DTEND", Some(values::written("DTEND", &at(11))));
        let made = send(None, Some(&event), &uid).unwrap().expect("the event made");
        let id = remote::text(&made, "id").unwrap().to_string();
        // (Whatever fails from here, the event made is taken away.)
        let tried = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            println!("made: id is ours {}", id == uid);
            // (Made twice by the same id: Google answers it is made already, nothing more made.)
            if provider == Provider::Google {
                assert!(send(None, Some(&event), &uid).unwrap().is_none());
                let url = format!("https://www.googleapis.com/calendar/v3/calendars/{}/events?maxResults=2500&showDeleted=true&singleEvents=false&syncToken={}", escaped(&primary), escaped(unbounded.as_deref().unwrap()));
                match remote::call(&token, &remote::Call::get(&url)) {
                    Ok((_, json)) => println!("unbounded cursor after the event made: {} changed", json.get("items").and_then(serde_json::Value::as_array).map_or(0, Vec::len)),
                    Err(failure) => println!("unbounded cursor after the event made: {failure:?}"),
                }
            }
            cursor = go_on(cursor.take(), &mut events);
            assert!(events.contains_key(&id), "the event made is read back");
            let before = event_of(&events[&id]).unwrap();
            let mut after = before.clone();
            crate::calendar::local::set(&mut after, "SUMMARY", Some(crate::calendar::ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "Glance 测试（已修改）".into() }));
            crate::calendar::local::set(&mut after, "DTSTART", Some(values::written("DTSTART", &at(11))));
            crate::calendar::local::set(&mut after, "DTEND", Some(values::written("DTEND", &at(12))));
            send(Some(&before), Some(&after), &id).unwrap();
            cursor = go_on(cursor.take(), &mut events);
            let changed = event_of(&events[&id]).unwrap();
            assert_eq!(changed.text("SUMMARY").as_deref(), Some("Glance 测试（已修改）"));
            let instant = |event: &crate::calendar::ics::Component| match values::moment(event.property("DTSTART").unwrap()).unwrap() {
                values::Moment::Utc(utc) => utc,
                values::Moment::Zoned(wall, zone) => crate::calendar::zone::instant(crate::calendar::zone::windows_zones::named(&zone).unwrap().as_ref(), wall),
                other => panic!("{other:?}"),
            };
            assert_eq!(instant(&changed), crate::calendar::zone::instant(crate::calendar::zone::windows_zones::this_pc().as_ref(), values::wall(tomorrow, 11 * 3600)));
            println!("changed: title and time read back as sent");
            changed
        }));
        let last = match &tried {
            Ok(changed) => changed.clone(),
            Err(_) => event_of(&made).unwrap(),
        };
        send(Some(&last), None, &id).unwrap();
        go_on(cursor.take(), &mut events);
        println!("taken away: gone from the next reading {}", !events.contains_key(&id) || events[&id].get("status").and_then(serde_json::Value::as_str) == Some("cancelled"));
        println!("cursors gone: {gone}");

        let again = refresh(provider, &refresh_token).unwrap();
        println!("refreshed: token {}, a new refresh token {}", !again.access.is_empty(), again.refresh.is_some());
        revoke(provider, again.refresh.as_deref().unwrap_or(&refresh_token));
        if provider == Provider::Google {
            println!("revoked: the refresh token works no more {}", refresh(provider, &refresh_token) == Err(Why::SignInAgain));
        }
        if let Err(panic) = tried {
            std::panic::resume_unwind(panic);
        }
    }

    /// The listener answers the browser's return with a page, and a stray request with nothing, then takes the code.
    #[test]
    fn the_listener_takes_the_code_the_browser_brings_back() {
        let listener = Listener::bind().unwrap();
        let port = listener.port;
        let asker = std::thread::spawn(move || {
            let mut stray = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stray.write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n").unwrap();
            let mut answer = String::new();
            stray.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 404"));
            let mut back = TcpStream::connect(("127.0.0.1", port)).unwrap();
            back.write_all(b"GET /?state=st&code=c0de HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut answer = String::new();
            back.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("Glance"));
        });
        assert_eq!(listener.wait("st", &AtomicBool::new(false), Lang::En), Ok("c0de".into()));
        asker.join().unwrap();
        assert_eq!(listener.wait("st", &AtomicBool::new(true), Lang::En), Err(Why::Cancelled));
    }
}
