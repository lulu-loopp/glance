//! HTTPS requests over Windows' own WinHTTP (its proxy settings, its certificate store): any method, headers sent and
//! received, a limit on what an answer may hold, and redirects followed as the caller says (a request carrying the
//! user's key is never sent on to another site). A request that changes nothing where it is sent (see `safe`) is sent
//! again once where nothing at all came back, as where a connection stalled before it was made.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_SECURE_PROTOCOLS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
};

/// How long a name is resolved, a connection made and an answer waited for (ms).
const RESOLVE_MS: i32 = 10_000;
const CONNECT_MS: i32 = 10_000;
const ANSWER_MS: i32 = 15_000;
/// The slowest line that what is sent is waited for on (bytes a millisecond: a quarter of a megabit a second).
const SLOWEST: usize = 32;
/// How many redirects are followed, at most.
const HOPS: usize = 5;

/// Where a redirect is followed to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Redirects {
    /// Anywhere over HTTPS (never on to plain HTTP).
    Follow,
    /// Within the same site (scheme, host and port) only: a request carrying the user's key. One elsewhere is
    /// answered as it is.
    SameSite,
    /// Never: answered as it is.
    Never,
}

/// A request: its method, address, headers (each a name and its value), what it sends, how large an answer may be,
/// and where redirects go.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub most: usize,
    pub redirects: Redirects,
}

impl<'a> Request<'a> {
    /// A GET of `url`, answers up to `most` bytes, redirects followed anywhere over HTTPS.
    pub fn get(url: &'a str, most: usize) -> Request<'a> {
        Request { method: "GET", url, headers: &[], body: None, most, redirects: Redirects::Follow }
    }
}

/// An answer: its status, its headers (each a name and its value, in order), its body.
#[derive(Clone, PartialEq, Debug)]
pub struct Response {
    pub status: u32,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Its first header `name` (in any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// Why a request got no answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failed {
    /// Not an address asked over HTTPS (or a header holding a line break).
    Address,
    /// The site was not reached, or stopped answering.
    Unreached,
    /// Its answer was larger than allowed.
    TooLarge,
}

/// How a request was not answered: nothing came back (no connection made, or none answering), or as `Failed` says.
enum Missed {
    Unanswered,
    Failed(Failed),
}

impl From<Missed> for Failed {
    fn from(missed: Missed) -> Self {
        match missed {
            Missed::Unanswered => Failed::Unreached,
            Missed::Failed(failed) => failed,
        }
    }
}

/// Whether a request of `method` changes nothing where it is sent (RFC 9110 9.2.1, and WebDAV's reading methods): sent
/// again, it is answered as it was. (Not a PUT or a DELETE, idempotent as they are: the first done unbeknown, the second
/// is answered otherwise, a conditional PUT refused, a DELETE not found.)
fn safe(method: &str) -> bool {
    ["GET", "HEAD", "OPTIONS", "TRACE", "PROPFIND", "REPORT"].iter().any(|known| known.eq_ignore_ascii_case(method))
}

/// What `url` answered `request` (see `once`), asked again once where nothing came back and it changes nothing.
fn answered(request: &Request, url: &str, follow: bool, here: bool) -> Result<Response, Failed> {
    match once(request, url, follow, here) {
        Err(Missed::Unanswered) if safe(request.method) => Ok(once(request, url, follow, here)?),
        answer => Ok(answer?),
    }
}

/// How WinHTTP's `error`, in sending a request or waiting for its answer, has it missed: nothing came back where the
/// site's name was not found, no connection was made, or one stalled or broke before an answer began. Every other (an
/// answer begun and refused, as one whose headers are too many or too long, or a certificate refused) failed.
fn missed_by(error: &windows::core::Error) -> Missed {
    /// ERROR_WINHTTP_TIMEOUT, _NAME_NOT_RESOLVED, _CANNOT_CONNECT, _CONNECTION_ERROR.
    const NOTHING_BACK: [u32; 4] = [12002, 12007, 12029, 12030];
    if NOTHING_BACK.iter().any(|&code| error.code() == windows::core::HRESULT::from_win32(code)) { Missed::Unanswered } else { Missed::Failed(Failed::Unreached) }
}

/// What `request` was answered.
pub fn call(request: &Request) -> Result<Response, Failed> {
    if request.headers.iter().any(|(name, value)| name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n'])) {
        return Err(Failed::Address);
    }
    let mut url = request.url.to_string();
    for _ in 0..=HOPS {
        let follow_here = request.redirects == Redirects::Follow;
        let answer = answered(request, &url, follow_here, false)?;
        if request.redirects != Redirects::SameSite || !(300..400).contains(&answer.status) {
            return Ok(answer);
        }
        let Some(next) = answer.header("Location").and_then(|location| same_site(&url, location)) else { return Ok(answer) };
        url = next;
    }
    Err(Failed::Unreached)
}

/// What `request` was answered by a program on this PC over plain HTTP on the loopback (`http://127.0.0.1:port/`,
/// what an AI tool serves its own windows: see `ai::signin`), which never leaves the PC. Nothing else is asked so.
pub fn call_here(request: &Request) -> Result<Response, Failed> {
    if request.headers.iter().any(|(name, value)| name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n'])) || loopback(request.url).is_none() {
        return Err(Failed::Address);
    }
    answered(request, request.url, false, true)
}

/// What follows `http://` in `url`, where it is the loopback's address with a port.
fn loopback(url: &str) -> Option<&str> {
    url.strip_prefix("http://").filter(|rest| rest.strip_prefix("127.0.0.1:").is_some_and(|port| port.starts_with(|c: char| c.is_ascii_digit())))
}

/// The site of `url`: its scheme, host and port, as written (lower case).
fn site_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(format!("{}{}", &url[..url.len() - rest.len()], &rest[..end]).to_ascii_lowercase())
}

/// Where `location`, a redirect from `from`, goes, where it stays on `from`'s site.
fn same_site(from: &str, location: &str) -> Option<String> {
    let site = site_of(from)?;
    if location.starts_with('/') && !location.starts_with("//") {
        return Some(format!("{}{location}", &from[..site.len()]));
    }
    (site_of(location)? == site).then(|| location.to_string())
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// What `url` answered `request` (redirects followed by WinHTTP where `follow`), over plain HTTP on the loopback too
/// where `here` (see `call_here`).
fn once(request: &Request, url: &str, follow: bool, here: bool) -> Result<Response, Missed> {
    // Over HTTPS, or (a debug build only) over plain HTTP to a site run on this PC.
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, here.then(|| loopback(url)).flatten().or_else(|| on_this_pc(url)).ok_or(Missed::Failed(Failed::Address))?),
    };
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(split);
    let path = if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    };
    let (host, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, port.parse().map_err(|_| Missed::Failed(Failed::Address))?),
        None => (host, if secure { INTERNET_DEFAULT_HTTPS_PORT } else { 80 }),
    };
    let agent = HSTRING::from(format!("Glance/{}", env!("CARGO_PKG_VERSION")));
    let mut lines = String::new();
    for (name, value) in request.headers {
        lines += &format!("{name}: {value}\r\n");
    }
    unsafe {
        let session = Handle(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(Missed::Unanswered);
        }
        let protocols = (WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3).to_ne_bytes();
        // Older systems know no TLS 1.3: then 1.2 alone.
        if WinHttpSetOption(Some(session.0), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&protocols)).is_err() {
            let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2.to_ne_bytes()));
        }
        // (Longer for the sending by what is sent, were the line that slow.)
        let _ = WinHttpSetTimeouts(session.0, RESOLVE_MS, CONNECT_MS, ANSWER_MS + (request.body.map_or(0, <[u8]>::len) / SLOWEST) as i32, ANSWER_MS);
        let connection = Handle(WinHttpConnect(session.0, &HSTRING::from(host), port, 0));
        if connection.0.is_null() {
            return Err(Missed::Unanswered);
        }
        let flags = if secure { WINHTTP_FLAG_SECURE } else { Default::default() };
        let opened = Handle(WinHttpOpenRequest(connection.0, &HSTRING::from(request.method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if opened.0.is_null() {
            return Err(Missed::Unanswered);
        }
        if !follow {
            WinHttpSetOption(Some(opened.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes())).map_err(|_| Missed::Unanswered)?;
        }
        let headers: Vec<u16> = lines.encode_utf16().collect();
        let headers = (!headers.is_empty()).then_some(headers.as_slice());
        let sent = match request.body {
            None => WinHttpSendRequest(opened.0, headers, None, 0, 0, 0),
            Some(body) => WinHttpSendRequest(opened.0, headers, Some(body.as_ptr().cast()), body.len() as u32, body.len() as u32, 0),
        };
        sent.map_err(|error| missed_by(&error))?;
        WinHttpReceiveResponse(opened.0, std::ptr::null_mut()).map_err(|error| missed_by(&error))?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(opened.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&mut status as *mut u32).cast()), &mut size, std::ptr::null_mut())
            .map_err(|_| Missed::Failed(Failed::Unreached))?;
        let headers = raw_headers(opened.0);
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 << 10];
        loop {
            let mut read = 0u32;
            WinHttpReadData(opened.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read).map_err(|_| Missed::Failed(Failed::Unreached))?;
            if read == 0 {
                return Ok(Response { status, headers, body });
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > request.most {
                return Err(Missed::Failed(Failed::TooLarge));
            }
        }
    }
}

/// The headers of the answer to `request` (its status line left out).
fn raw_headers(request: *mut core::ffi::c_void) -> Vec<(String, String)> {
    let mut size = 0u32;
    unsafe {
        let _ = WinHttpQueryHeaders(request, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), None, &mut size, std::ptr::null_mut());
        if size == 0 {
            return Vec::new();
        }
        let mut text = vec![0u16; size as usize / 2 + 1];
        if WinHttpQueryHeaders(request, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), Some(text.as_mut_ptr().cast()), &mut size, std::ptr::null_mut()).is_err() {
            return Vec::new();
        }
        headers_of(&String::from_utf16_lossy(&text[..size as usize / 2]))
    }
}

/// Header lines (CRLF between them, the status line first) as names and values.
fn headers_of(text: &str) -> Vec<(String, String)> {
    text.split("\r\n").skip(1).filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_string(), value.trim().to_string())).collect()
}

/// What follows `http://` in `url`, where it is a site run on this PC (its address and port), for a debug build to
/// be tried against. A release build asks nothing but over HTTPS.
#[cfg(debug_assertions)]
fn on_this_pc(url: &str) -> Option<&str> {
    url.strip_prefix("http://").filter(|rest| rest.starts_with("127.0.0.1:") || rest.starts_with("localhost:"))
}

#[cfg(not(debug_assertions))]
fn on_this_pc(_url: &str) -> Option<&str> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_may_be_sent_twice_is_sent_again() {
        for method in ["GET", "head", "OPTIONS", "PROPFIND", "REPORT"] {
            assert!(safe(method), "{method}");
        }
        for method in ["POST", "PATCH", "PUT", "DELETE", "PROPPATCH", "MKCOL", "LOCK"] {
            assert!(!safe(method), "{method}");
        }
        // (Sent again where nothing came back, not where an answer began and was refused.)
        let error = |code: u32| windows::core::Error::from(windows::core::HRESULT::from_win32(code));
        for code in [12002, 12007, 12029, 12030] {
            assert!(matches!(missed_by(&error(code)), Missed::Unanswered), "{code}");
        }
        for code in [12152, 12156, 12175, 12181, 12183] {
            assert!(matches!(missed_by(&error(code)), Missed::Failed(Failed::Unreached)), "{code}");
        }
    }

    #[test]
    fn a_redirect_is_followed_on_its_own_site_only() {
        let from = "https://graph.microsoft.com/v1.0/me/events?x=1";
        assert_eq!(same_site(from, "/v1.0/next?y=2").as_deref(), Some("https://graph.microsoft.com/v1.0/next?y=2"));
        assert_eq!(same_site(from, "https://GRAPH.microsoft.com/a").as_deref(), Some("https://GRAPH.microsoft.com/a"));
        assert_eq!(same_site(from, "https://graph.microsoft.com.evil.example/a"), None);
        assert_eq!(same_site(from, "https://graph.microsoft.com:8443/a"), None);
        assert_eq!(same_site(from, "//elsewhere.example/a"), None);
        assert_eq!(same_site(from, "http://graph.microsoft.com/a"), None);
    }

    #[test]
    fn headers_are_read_by_name() {
        let headers = headers_of("HTTP/1.1 200 OK\r\nETag: \"abc\"\r\nContent-Type: text/calendar; charset=utf-8\r\nRetry-After: 30\r\n\r\n");
        let response = Response { status: 200, headers, body: Vec::new() };
        assert_eq!(response.header("etag"), Some("\"abc\""));
        assert_eq!(response.header("Retry-After"), Some("30"));
        assert_eq!(response.header("Location"), None);
    }

    #[test]
    fn a_header_that_would_begin_another_is_not_sent() {
        let request = Request { method: "GET", url: "https://example.com/", headers: &[("X", "a\r\nY: b")], body: None, most: 1, redirects: Redirects::Never };
        assert_eq!(call(&request), Err(Failed::Address));
    }
}
