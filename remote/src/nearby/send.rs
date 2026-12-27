//! This PC as a sender, and as one device telling another of itself: LocalSend's client side. Every connection to a
//! device that speaks HTTPS is pinned to the fingerprint it announced, and presents this PC's certificate.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use super::link::Outgoing;
use super::{http, tls, Device, Event, Info, Told, API};

/// How long a device is given to be reached, and to answer what it is asked (but an offer, which waits on its user).
const REACH: Duration = Duration::from_secs(3);
const ANSWER: Duration = Duration::from_secs(10);
/// How long a device's user is given to take what is offered.
const OFFER: Duration = Duration::from_secs(120);
/// Glance is told of a sending's progress at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// How often an offer waiting on the device's user looks whether it was cancelled meanwhile.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// An offer the device has not answered within this is held for its user to answer (a device answers at once what it
/// turns away by itself: a PIN not right, another sending going on).
const HELD: Duration = Duration::from_millis(1000);

/// How a sending of this PC's goes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// Offered: the device's user is to take it.
    Waiting,
    /// Held for a paired phone this PC did not reach to take, over what it is paired by (see `page::Pages::hold`).
    Held,
    /// `done` bytes gone `of` all. (Of none: being got ready, its files looked at and brought here from a cloud.)
    Sending { done: u64, of: u64 },
    Sent,
    /// Over, `sent` of the `of` things offered taken there: its user did not take the others.
    SentPart { sent: usize, of: usize },
    /// Its user turned it down.
    Refused,
    /// It is receiving another sending.
    Busy,
    /// It asks for a PIN (see `Job::give_pin`), and how many given it turned down so far.
    Pin { tried: u32 },
    Cancelled,
    Failed { why: String },
}

/// A sending going on, as Glance has a say in it: whether it is cancelled, and the PIN the device asked for, given.
#[derive(Default)]
pub struct Job {
    cancelled: AtomicBool,
    pin: Mutex<Option<String>>,
    given: Condvar,
}

impl Job {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // (Held while told: one waiting for a PIN either saw it cancelled or is woken.)
        let _pin = self.pin.lock().unwrap();
        self.given.notify_all();
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// The PIN the device asked for, given (used once).
    pub fn give_pin(&self, pin: String) {
        *self.pin.lock().unwrap() = Some(pin);
        self.given.notify_all();
    }

    /// The PIN given, waited for up to `most`: none where it was cancelled meanwhile, or none was given.
    fn pin_given(&self, most: Duration) -> Option<String> {
        let until = Instant::now() + most;
        let mut pin = self.pin.lock().unwrap();
        loop {
            if self.cancelled() {
                return None;
            }
            if let Some(pin) = pin.take() {
                return Some(pin);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            pin = self.given.wait_timeout(pin, left).unwrap().0;
        }
    }
}

/// Something both read and written: a connection, over TLS or not.
pub trait Stream: Read + Write {}
impl<S: Read + Write> Stream for S {}

/// A connection to `address`:`port`, over TLS pinned to `fingerprint` where `https`.
pub fn connect(own: &tls::Own, address: IpAddr, port: u16, https: bool, fingerprint: &str, quiet: Duration) -> std::io::Result<Box<dyn Stream + Send>> {
    connected(own, address, port, https, fingerprint, quiet).map(|(stream, _)| stream)
}

/// A connection as `connect` makes it, and its socket's handle, to end what it waits on from elsewhere (valid while
/// the connection is). Over TLS, its handshake made: one made is to the device of `fingerprint`, which nothing else
/// at that address could be.
fn connected(own: &tls::Own, address: IpAddr, port: u16, https: bool, fingerprint: &str, quiet: Duration) -> std::io::Result<(Box<dyn Stream + Send>, RawSocket)> {
    use std::os::windows::io::AsRawSocket;
    let socket = TcpStream::connect_timeout(&SocketAddr::new(address, port), REACH)?;
    let raw = socket.as_raw_socket();
    let waits = |socket: &TcpStream, most: Duration| socket.set_read_timeout(Some(most)).and_then(|_| socket.set_write_timeout(Some(most)));
    if !https {
        waits(&socket, quiet)?;
        return Ok((Box::new(socket), raw));
    }
    // (The handshake given as long as reaching it: a device that takes the connection and says nothing is not
    // reached, and that soon. `quiet` is for what its user is given to answer, after.)
    waits(&socket, REACH)?;
    let config = own.client(fingerprint).map_err(std::io::Error::other)?;
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(address.into())).map_err(std::io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(tls, socket);
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock)?;
    }
    waits(&stream.sock, quiet)?;
    Ok((Box::new(stream), raw))
}

type RawSocket = std::os::windows::io::RawSocket;

/// What waits on the connection `socket` given up. (Shutting a socket down wakes no wait on Windows: what waits on it is
/// cancelled.)
fn give_up(socket: RawSocket) {
    unsafe {
        let _ = windows::Win32::System::IO::CancelIoEx(windows::Win32::Foundation::HANDLE(socket as *mut std::ffi::c_void), None);
    }
}

/// How offering a sending to a device went wrong: the device was not reached (nothing answered at its address, or
/// not as the device of its fingerprint: nothing was offered there), the sending was cancelled before anything of it
/// was offered, or the offer was broken off on the way.
enum Unoffered {
    Unreached(std::io::Error),
    Cancelled,
    Broken(std::io::Error),
}

/// Offers `body` to `device` at `path` (`prepare-upload`), waiting on its user up to `OFFER`: its answer. Nothing of it
/// goes where `job` was cancelled by the time the device is reached (words are in the offer itself), and the
/// connection is ended where it is cancelled while the answer is waited for; `held` told once
/// the device has held it `HELD` unanswered (its user is asked).
fn offered(own: &tls::Own, device: &Device, path: &str, body: &[u8], job: &Job, held: Option<&(dyn Fn() + Sync)>) -> Result<(u16, Vec<u8>), Unoffered> {
    if job.cancelled() {
        return Err(Unoffered::Cancelled);
    }
    let (mut stream, socket) = connected(own, device.address, device.port, device.https, &device.fingerprint, OFFER).map_err(Unoffered::Unreached)?;
    if job.cancelled() {
        return Err(Unoffered::Cancelled);
    }
    // (Whether it was answered, held while `held` is told: told first, or not at all.)
    let answered = Mutex::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (since, mut held) = (Instant::now(), held);
            loop {
                {
                    let answered = answered.lock().unwrap();
                    if *answered {
                        return;
                    }
                    // (Each time it looks: what was not waiting yet is given up at the next.)
                    if job.cancelled() {
                        give_up(socket);
                    } else if since.elapsed() >= HELD {
                        if let Some(held) = held.take() {
                            held();
                        }
                    }
                }
                std::thread::sleep(LOOK_EVERY);
            }
        });
        // (Its connection closed only after, its socket being what is given up.)
        let answer = asked(&mut stream, "POST", path, &http::host_of(device.address), body);
        *answered.lock().unwrap() = true;
        answer.map_err(Unoffered::Broken)
    })
}

/// Asks `stream` `method` `path` (the API's) of `host`, with `body` (JSON): the answer's status and body.
fn asked(stream: impl Read + Write, method: &str, path: &str, host: &str, body: &[u8]) -> std::io::Result<(u16, Vec<u8>)> {
    asked_whole(stream, method, &format!("{API}{path}"), host, body, 1 << 20, false)
}

/// Asks `stream` `method` `path` (whole, with its query) of `host`, with `body` (JSON): the answer's status and body,
/// `most` bytes of it at most (more is an error). `packed`: it may come packed (a paired PC's).
fn asked_whole(mut stream: impl Read + Write, method: &str, path: &str, host: &str, body: &[u8], most: usize, packed: bool) -> std::io::Result<(u16, Vec<u8>)> {
    match packed {
        true => http::ask_packed(&mut stream, method, path, host, body.len() as u64)?,
        false => http::ask(&mut stream, method, path, host, body.len() as u64, true)?,
    }
    stream.write_all(body)?;
    stream.flush()?;
    let mut head = http::head(&mut stream, true)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "no answer"))?;
    let came = http::Body::of(&mut head, &mut stream, true)?.whole(most)?;
    let answer = http::unpacked(&head, came, most)?;
    Ok((head.status, answer))
}

/// Asks the device of `fingerprint` at `at` (over HTTPS, pinned to it, presenting this PC's certificate) `method`
/// `path` (whole, with its query) with `body` (JSON), waiting `quiet` at most for each piece of the answer and `whole`
/// at most for all of it (each piece begun by then): its status and body, `most` bytes of it at most.
#[allow(clippy::too_many_arguments)]
pub fn ask_pinned(own: &tls::Own, at: SocketAddr, fingerprint: &str, method: &str, path: &str, body: &[u8], quiet: Duration, whole: Duration, most: usize) -> std::io::Result<(u16, Vec<u8>)> {
    let until = Instant::now() + whole;
    let stream = connect(own, at.ip(), at.port(), true, fingerprint, quiet)?;
    asked_whole(Until { stream, until }, method, path, &http::host_of(at.ip()), body, most, true)
}

/// A connection each read and write on which begins by `until` (one after it fails): a request on it is over that soon,
/// however its other side trickles what it says (each wait on it as long as the connection lets it be).
struct Until<S> {
    stream: S,
    until: Instant,
}

impl<S: Read> Read for Until<S> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        left(self.until)?;
        self.stream.read(into)
    }
}

impl<S: Write> Write for Until<S> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        left(self.until)?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// A request of a paired PC's that another thread may break off (a newer search to that PC, a fetch stopped, the time
/// it was given over): what it waits on is given up at once, and it fails.
#[derive(Default)]
pub struct Breakable {
    socket: Mutex<Option<RawSocket>>,
    broken: AtomicBool,
}

impl Breakable {
    /// Broken off: what it waits on now given up, and anything it would wait on after.
    pub fn break_off(&self) {
        let socket = self.socket.lock().unwrap();
        self.broken.store(true, Ordering::SeqCst);
        if let Some(socket) = *socket {
            // (Shutting a socket down wakes no wait on Windows: what waits on it is cancelled.)
            unsafe {
                let _ = windows::Win32::System::IO::CancelIoEx(windows::Win32::Foundation::HANDLE(socket as *mut std::ffi::c_void), None);
            }
        }
    }

    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::SeqCst)
    }

    /// The connection `socket` now waited on, unless it is broken off already: known to it till what this gives is
    /// let go of.
    fn waits_on(&self, socket: &TcpStream) -> std::io::Result<Waiting<'_>> {
        use std::os::windows::io::AsRawSocket;
        let mut held = self.socket.lock().unwrap();
        if self.broken() {
            return Err(broken_off());
        }
        *held = Some(socket.as_raw_socket());
        Ok(Waiting(self))
    }

    /// Fails where it is broken off (what a request would read or write next is not).
    fn unbroken(&self) -> std::io::Result<()> {
        match self.broken() {
            true => Err(broken_off()),
            false => Ok(()),
        }
    }
}

/// (Not `Interrupted`: what reads or writes whole, as `read_exact` and `write_all` do, tries that again, forever here.)
fn broken_off() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "broken off")
}

/// A connection known to a `Breakable` as the one it waits on: no longer as this is let go of, which is before the
/// connection closes (a socket's handle, closed, may be given to another connection, whose waits a break would then
/// cancel).
struct Waiting<'a>(&'a Breakable);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        *self.0.socket.lock().unwrap() = None;
    }
}

/// A connection to a paired PC that its request's `Breakable` breaks off: what waits on it then is cancelled, and each
/// read and write after it fails (a break between two of them, which cancels nothing, ends it all the same). Let go
/// of, it is no longer known to the `Breakable` before it closes (its fields go in their order).
struct Watched<'a> {
    waiting: Waiting<'a>,
    stream: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
}

impl Read for Watched<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.waiting.0.unbroken()?;
        self.stream.read(into)
    }
}

impl Write for Watched<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.waiting.0.unbroken()?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// The time left till `until`, none where it is over.
fn left(until: Instant) -> std::io::Result<Duration> {
    until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "the time is over"))
}

/// A connection to the PC of `fingerprint` at `at` (over TLS pinned to it, this PC's certificate presented), all of
/// it made by `until`, each wait on it no longer than what is left then, given up as `breakable` is broken off.
fn connected_until<'a>(own: &tls::Own, at: SocketAddr, fingerprint: &str, until: Instant, breakable: &'a Breakable) -> std::io::Result<Watched<'a>> {
    breakable.unbroken()?;
    let socket = TcpStream::connect_timeout(&at, left(until)?.min(REACH))?;
    // (Declared after the socket: on the way out before it is watched, let go of before the socket closes.)
    let waiting = breakable.waits_on(&socket)?;
    let waits = |socket: &TcpStream| -> std::io::Result<()> {
        let most = left(until)?;
        socket.set_read_timeout(Some(most))?;
        socket.set_write_timeout(Some(most))
    };
    waits(&socket)?;
    let config = own.client(fingerprint).map_err(std::io::Error::other)?;
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(at.ip().into())).map_err(std::io::Error::other)?;
    let mut watched = Watched { waiting, stream: rustls::StreamOwned::new(tls, socket) };
    while watched.stream.conn.is_handshaking() {
        breakable.unbroken()?;
        let stream = &mut watched.stream;
        stream.conn.complete_io(&mut stream.sock)?;
    }
    waits(&watched.stream.sock)?;
    Ok(watched)
}

/// Asks the PC of `fingerprint` at `at` `method` `path` (whole, with its query) with `body` (JSON), all of it by
/// `until` and broken off as `breakable` is: the answer's status and body, `most` bytes of it at most.
/// (Not connected: the outer error, nothing was asked. Connected: the answer, or how asking failed after it may have
/// been heard.)
pub fn ask_until(own: &tls::Own, at: SocketAddr, fingerprint: &str, method: &str, path: &str, body: &[u8], most: usize, until: Instant, breakable: &Breakable) -> std::io::Result<std::io::Result<(u16, Vec<u8>)>> {
    connected_until(own, at, fingerprint, until, breakable).map(|stream| asked_whole(Until { stream, until }, method, path, &http::host_of(at.ip()), body, most, true))
}

/// What a file fetched said of itself in its answer's head: how long it is and when it was written (ms since 1970).
pub struct Coming {
    pub length: u64,
    pub written: Option<u64>,
}

/// Fetches `path` (whole, with its query) of the PC of `fingerprint` at `at`, each wait on it `quiet` at most and
/// broken off as `breakable` is: refused, its status and what it said (`MOST_REFUSAL` at most); else what its head
/// says of the file, and its bytes given to `take` as they come (what `take` refuses ends it).
pub fn fetch_pinned<E: From<std::io::Error>>(own: &tls::Own, at: SocketAddr, fingerprint: &str, path: &str, quiet: Duration, breakable: &Breakable, take: impl FnOnce(&Coming, &mut dyn Read) -> Result<(), E>) -> Result<Result<(), (u16, Value)>, E> {
    const MOST_REFUSAL: usize = 1 << 16;
    let fetched = (|| -> Result<Result<(), (u16, Value)>, E> {
        let mut stream = connected_until(own, at, fingerprint, Instant::now() + quiet, breakable)?;
        // (Each wait as long as `quiet` from here on, the file being as long as it is.)
        stream.stream.sock.set_read_timeout(Some(quiet)).map_err(E::from)?;
        stream.stream.sock.set_write_timeout(Some(quiet)).map_err(E::from)?;
        http::ask(&mut stream, "GET", path, &http::host_of(at.ip()), 0, true)?;
        stream.flush()?;
        let mut head = http::head(&mut stream, true)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "no answer"))?;
        if head.status != 200 {
            let said = http::Body::of(&mut head, &mut stream, true)?.whole(MOST_REFUSAL)?;
            return Ok(Err((head.status, serde_json::from_slice(&said).unwrap_or_default())));
        }
        let length = head.header("content-length").and_then(|length| length.trim().parse().ok()).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no length"))?;
        let coming = Coming { length, written: head.header("glance-written").and_then(|written| written.trim().parse().ok()) };
        let mut body = http::Body::of(&mut head, &mut stream, true)?;
        take(&coming, &mut body)?;
        Ok(Ok(()))
    })();
    fetched
}

/// This PC as it tells of itself to another (with its port and protocol, which an answer leaves out), as it registers,
/// offers files, and announces itself (see `discover::announcement`).
pub(super) fn mine(me: &Info) -> Value {
    json!({ "alias": me.alias, "version": super::VERSION, "deviceModel": me.device_model, "deviceType": me.device_type, "fingerprint": me.fingerprint, "port": me.port, "protocol": "https", "download": false, "glance": true, "addresses": me.addresses, "pair": super::pair::VERSION })
}

/// How reaching a device by its address alone went wrong.
#[derive(Debug, PartialEq)]
pub enum Unreached {
    /// Nothing answered there.
    Nothing,
    /// Something answered, but not as a LocalSend device does (or it said it holds another certificate than the one
    /// it presented).
    NotLocalSend,
}

/// What the device at `at` says of itself (`info`), reached by its address alone: over HTTPS, its fingerprint the
/// one of the certificate it presented (one that says it is another's is no LocalSend device); where no TLS handshake
/// is made there (a LocalSend with encryption off answers a TLS greeting with an error, or drops the connection), over
/// plain HTTP, its fingerprint as it says. Its port and protocol are set as it was reached.
pub fn reached(own: &tls::Own, at: SocketAddr) -> Result<Info, Unreached> {
    let socket = TcpStream::connect_timeout(&at, REACH).map_err(|_| Unreached::Nothing)?;
    let _ = socket.set_read_timeout(Some(ANSWER));
    let _ = socket.set_write_timeout(Some(ANSWER));
    let (config, seen) = own.client_seeing().map_err(|_| Unreached::NotLocalSend)?;
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(at.ip().into())).map_err(|_| Unreached::NotLocalSend)?;
    let info = |answer: std::io::Result<(u16, Vec<u8>)>| -> Result<Info, Unreached> {
        match answer {
            Ok((200, body)) => serde_json::from_slice::<Info>(&body).ok().filter(|info| !info.fingerprint.is_empty()).ok_or(Unreached::NotLocalSend),
            _ => Err(Unreached::NotLocalSend),
        }
    };
    let mut stream = rustls::StreamOwned::new(tls, socket);
    let shaken = (|| -> std::io::Result<()> {
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        Ok(())
    })();
    if shaken.is_ok() {
        // (Spoken over TLS: what is said there is what it is, nothing asked over plain HTTP.)
        let mut said = info(asked(stream, "GET", "/info", &http::host_of(at.ip()), b""))?;
        let proven = seen.fingerprint().ok_or(Unreached::NotLocalSend)?;
        if !said.fingerprint.eq_ignore_ascii_case(&proven) {
            return Err(Unreached::NotLocalSend);
        }
        said.fingerprint = proven;
        said.port = Some(at.port());
        said.protocol = Some("https".into());
        return Ok(said);
    }
    // (No TLS spoken there: asked again over plain HTTP.)
    let socket = TcpStream::connect_timeout(&at, REACH).map_err(|_| Unreached::Nothing)?;
    let _ = socket.set_read_timeout(Some(ANSWER));
    let _ = socket.set_write_timeout(Some(ANSWER));
    let mut said = info(asked(socket, "GET", "/info", &http::host_of(at.ip()), b""))?;
    said.fingerprint = said.fingerprint.to_ascii_uppercase();
    said.port = Some(at.port());
    said.protocol = Some("http".into());
    Ok(said)
}

/// Tells the device at `address` (which announced `info`) of this PC (`register`): what it says of itself back.
pub fn register(own: &tls::Own, me: &Info, address: IpAddr, info: &Info) -> std::io::Result<Info> {
    let https = info.protocol.as_deref() != Some("http");
    let stream = connect(own, address, info.port.unwrap_or(super::PORT), https, &info.fingerprint, ANSWER)?;
    let (status, body) = asked(stream, "POST", "/register", &http::host_of(address), mine(me).to_string().as_bytes())?;
    if status != 200 {
        return Err(std::io::Error::other(format!("register answered {status}")));
    }
    serde_json::from_slice(&body).map_err(std::io::Error::other)
}

/// What `device` says of itself (`info`), reached pinned to the fingerprint it announced: the handshake proves it holds
/// that certificate. One that speaks plain HTTP proves nothing, and is not asked.
pub fn proven(own: &tls::Own, device: &Device) -> std::io::Result<Info> {
    if !device.https {
        return Err(std::io::Error::other("it does not speak HTTPS"));
    }
    let stream = connect(own, device.address, device.port, true, &device.fingerprint, ANSWER)?;
    let (status, body) = asked(stream, "GET", "/info", &http::host_of(device.address), b"")?;
    if status != 200 {
        return Err(std::io::Error::other(format!("info answered {status}")));
    }
    serde_json::from_slice(&body).map_err(std::io::Error::other)
}

/// The kind a file is, by its name, as LocalSend's devices are told (they sort and open by it).
pub fn kind_of(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, after)| after).to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "apk" => "application/vnd.android.package-archive",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// Sends `files` to `device` as this PC (`own`, telling of itself as `me`), Glance told how it goes as sending
/// `number`; given up where `job` is cancelled meanwhile, a PIN the device asks for taken from it (see `Job`). Where
/// the device was not reached at all (nothing of the sending offered there), nothing is told of how it ended, and
/// false is returned: it may go another way.
pub fn send(own: &tls::Own, me: &Info, device: &Device, files: &[Outgoing], number: u64, told: &Arc<dyn Told>, job: &Job) -> bool {
    let tell = |state: State| told.tell(Event::Sending { job: number, state });
    let state = match sending(own, me, device, files, job, &tell) {
        // (Its connection ended as it was cancelled: cancelled, however that ended it.)
        Ok(None) | Err(_) if job.cancelled() => State::Cancelled,
        Ok(Some(state)) => state,
        Ok(None) => {
            crate::journal::note(format!("nearby: {} ({}) not reached", device.alias, device.address));
            return false;
        }
        Err(error) => State::Failed { why: error.to_string() },
    };
    crate::journal::note(format!("nearby: sent {} files to {} ({}): {state:?}", files.len(), device.alias, device.address));
    tell(state);
    true
}

/// How long the file `path` is, brought here first where Windows has it in a cloud alone (OneDrive's files on demand): read
/// through, as long as that takes, given up as `job` is cancelled. Done before anything is asked of the device, which gives
/// up a sending nothing comes of for a minute (LocalSend's, and Glance's): nothing of it waits for a cloud. `waits` told all
/// the while.
pub(super) fn here(path: &std::path::Path, job: &Job, waits: &mut dyn FnMut()) -> std::io::Result<u64> {
    use std::sync::mpsc::{sync_channel, RecvTimeoutError};
    let meta = std::fs::metadata(path)?;
    if !super::fetch::in_the_cloud(&meta) {
        return Ok(meta.len());
    }
    // (Read on a thread of its own, a read waiting for the cloud as long as that takes: given up, it ends with its next
    // piece, nobody there to hear of it.)
    let (gives, brought) = sync_channel(0);
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let read = (|| {
            let mut file = std::fs::File::open(&path)?;
            let mut piece = vec![0u8; 256 << 10];
            let mut long = 0;
            loop {
                match file.read(&mut piece)? {
                    0 => return Ok(long),
                    read => long += read as u64,
                }
                if gives.send(None).is_err() {
                    return Err(broken_off());
                }
            }
        })();
        let _ = gives.send(Some(read));
    });
    loop {
        let came = brought.recv_timeout(LOOK_EVERY);
        if job.cancelled() {
            return Err(broken_off());
        }
        match came {
            Ok(Some(read)) => return read,
            Err(RecvTimeoutError::Disconnected) => return Err(broken_off()),
            Ok(None) | Err(RecvTimeoutError::Timeout) => waits(),
        }
    }
}

/// What tells `tell` that a sending is being got ready, nothing of it asked or gone yet: now and then, however often called.
pub(super) fn getting_ready(tell: impl Fn(State)) -> impl FnMut() {
    let mut told = Instant::now();
    move || {
        if told.elapsed() >= PROGRESS_EVERY {
            told = Instant::now();
            tell(State::Sending { done: 0, of: 0 });
        }
    }
}

/// A file is another than the one offered.
pub(super) fn changed_since() -> std::io::Error {
    std::io::Error::other("a file was changed while it was being sent")
}

/// How a sending to `device` ended (see `send`): none where the device was not reached.
fn sending(own: &tls::Own, me: &Info, device: &Device, outgoing: &[Outgoing], job: &Job, tell: &(dyn Fn(State) + Sync)) -> std::io::Result<Option<State>> {
    let host = http::host_of(device.address);
    // What each is: its id (its place), its name, how large it is, what it is; words their own preview, as LocalSend
    // tells text (alone, a message the device shows, answering 204: nothing to upload).
    let mut files = Vec::new();
    // (Many on a slow drive take long to look at, and one in the cloud to bring: that it goes on is told, and it ends as it
    // is cancelled.)
    let mut readies = getting_ready(tell);
    for (at, thing) in outgoing.iter().enumerate() {
        if job.cancelled() {
            return Ok(Some(State::Cancelled));
        }
        readies();
        let (name, size, kind, words) = match thing {
            Outgoing::File { path, name } => (name, here(path, job, &mut readies)?, kind_of(name), None),
            Outgoing::Words { words, name } => (name, words.len() as u64, "text/plain", Some(words.as_str())),
        };
        files.push((format!("f{at}"), name.clone(), size, kind, words, thing));
    }
    let named: serde_json::Map<String, Value> = files.iter().map(|(id, name, size, kind, words, _)| (id.clone(), json!({ "id": id, "fileName": name, "size": size, "fileType": kind, "sha256": null, "preview": words }))).collect();
    tell(State::Waiting);
    let offer = json!({ "info": mine(me), "files": named }).to_string();
    // Offered, and again with each PIN given while the device asks for one (it turns a PIN not right down at once:
    // offered with one, it is waiting on its user only once the device holds it).
    let (mut pin, mut tried) = (None::<String>, 0u32);
    let waiting = || tell(State::Waiting);
    let taken_back = |path: &str| {
        let _ = connect(own, device.address, device.port, device.https, &device.fingerprint, ANSWER).and_then(|stream| asked(stream, "POST", path, &host, b""));
    };
    let (status, body) = loop {
        let path = match &pin {
            Some(pin) => format!("/prepare-upload?pin={}", http::escaped(pin)),
            None => "/prepare-upload".to_string(),
        };
        let answer = offered(own, device, &path, offer.as_bytes(), job, pin.is_some().then_some(&waiting as &(dyn Fn() + Sync)));
        let (status, body) = match answer {
            Ok(answer) => answer,
            Err(Unoffered::Cancelled) => return Ok(Some(State::Cancelled)),
            // (Cancelled while it was asked: told, so that it stops asking its user. No session of it is known.)
            Err(Unoffered::Broken(_)) if job.cancelled() => {
                taken_back("/cancel");
                return Ok(Some(State::Cancelled));
            }
            // (Not reached at first: nothing of it is there. Reached once, with a PIN asked for, it is what broke.)
            Err(Unoffered::Unreached(_)) if pin.is_none() => return Ok(None),
            Err(Unoffered::Unreached(error) | Unoffered::Broken(error)) => return Err(error),
        };
        if status != 401 {
            break (status, body);
        }
        if job.cancelled() {
            return Ok(Some(State::Cancelled));
        }
        if pin.is_some() {
            tried += 1;
        }
        tell(State::Pin { tried });
        match job.pin_given(OFFER) {
            Some(given) => pin = Some(given),
            None if job.cancelled() => return Ok(Some(State::Cancelled)),
            None => return Ok(Some(State::Failed { why: "no PIN was given".into() })),
        }
    };
    match status {
        200 => {}
        // (Nothing is to come there: words alone, it has whole from the offer. Of anything else its user took nothing.)
        204 => return Ok(Some(if matches!(outgoing, [Outgoing::Words { .. }]) { State::Sent } else { State::Refused })),
        403 => return Ok(Some(State::Refused)),
        409 | 429 => return Ok(Some(State::Busy)),
        other => return Ok(Some(State::Failed { why: format!("the offer was answered {other}") })),
    }
    let answer: Value = serde_json::from_slice(&body).map_err(std::io::Error::other)?;
    let session = answer.get("sessionId").and_then(Value::as_str).ok_or_else(|| std::io::Error::other("no session"))?.to_string();
    let tokens = answer.get("files").and_then(Value::as_object).cloned().unwrap_or_default();
    // (A thing the device did not want has no token: left out.)
    let taken: Vec<_> = files.iter().filter_map(|(id, _, size, _, _, thing)| Some((id, *size, thing, tokens.get(id)?.as_str()?))).collect();
    if taken.is_empty() {
        return Ok(Some(State::Refused));
    }
    let of: u64 = taken.iter().map(|(_, size, ..)| size).sum();
    let mut done = 0u64;
    let mut told = Instant::now();
    tell(State::Sending { done, of });
    // (Given up from here, the device is told: it waits for the rest else, and takes no other sending meanwhile.)
    let given_up = |error: std::io::Error| {
        taken_back(&format!("/cancel?sessionId={}", http::escaped(&session)));
        error
    };
    for &(id, size, thing, token) in &taken {
        // (Words the device keeps as a file: their own bytes, as UTF-8.)
        let opened = |path: &std::path::Path| {
            let file = std::fs::File::open(path)?;
            if file.metadata()?.len() == size { Ok(file) } else { Err(changed_since()) }
        };
        let mut from: Box<dyn Read> = match thing {
            Outgoing::File { path, .. } => Box::new(opened(path).map_err(given_up)?),
            Outgoing::Words { words, .. } => Box::new(std::io::Cursor::new(words.as_bytes())),
        };
        let mut stream = connect(own, device.address, device.port, device.https, &device.fingerprint, ANSWER)?;
        let path_query = format!("{API}/upload?sessionId={}&fileId={}&token={}", http::escaped(&session), http::escaped(id), http::escaped(token));
        http::ask(&mut stream, "POST", &path_query, &host, size, false)?;
        let mut chunk = vec![0u8; 256 << 10];
        let mut gone = 0u64;
        loop {
            if job.cancelled() {
                drop(stream);
                taken_back(&format!("/cancel?sessionId={}", http::escaped(&session)));
                return Ok(Some(State::Cancelled));
            }
            let read = match from.read(&mut chunk) {
                Ok(read) => read,
                Err(error) => {
                    drop(stream);
                    return Err(given_up(error));
                }
            };
            gone += read as u64;
            // (Written to meanwhile: the device was told how long it is, and would take what is not whole for all of it.)
            if gone > size || (read == 0 && gone < size) {
                drop(stream);
                return Err(given_up(changed_since()));
            }
            if read == 0 {
                break;
            }
            stream.write_all(&chunk[..read])?;
            done += read as u64;
            if told.elapsed() >= PROGRESS_EVERY {
                told = Instant::now();
                tell(State::Sending { done, of });
            }
        }
        stream.flush()?;
        let mut head = http::head(&mut stream, true)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "no answer to a file"))?;
        let _ = http::Body::of(&mut head, &mut stream, true).and_then(|body| body.whole(1 << 16));
        if head.status != 200 {
            return Ok(Some(State::Failed { why: format!("a file was answered {}", head.status) }));
        }
    }
    Ok(Some(if taken.len() == files.len() { State::Sent } else { State::SentPart { sent: taken.len(), of: files.len() } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read and written by its time and no later, however little comes at a time: what is read after it fails.
    #[test]
    fn a_connection_is_read_till_its_time_alone() {
        struct Trickle;
        impl Read for Trickle {
            fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(5));
                into[0] = b'x';
                Ok(1)
            }
        }
        let began = Instant::now();
        let mut until = Until { stream: Trickle, until: began + Duration::from_millis(60) };
        let read = until.read_to_end(&mut Vec::new());
        assert_eq!(read.map_err(|error| error.kind()), Err(std::io::ErrorKind::TimedOut));
        assert!(began.elapsed() < Duration::from_millis(500));
        assert!(Until { stream: Vec::new(), until: began }.write(b"x").is_err());
    }

    /// A connection broken off between two writes or reads fails the next of them for good: `write_all` and
    /// `read_exact` (which try again what was only interrupted) end with it rather than trying it forever.
    #[test]
    fn a_connection_broken_off_between_calls_fails_them_for_good() {
        let dir = crate::test_path("watched");
        let own = tls::Own::in_folder(&dir).unwrap();
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = listener.local_addr().unwrap();
        let (ended, end) = std::sync::mpsc::channel();
        for writes in [true, false] {
            let socket = TcpStream::connect(at).unwrap();
            let _held = listener.accept().unwrap();
            let config = own.client(&own.fingerprint).unwrap();
            let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(at.ip().into())).unwrap();
            let ended = ended.clone();
            std::thread::spawn(move || {
                let breakable = Breakable::default();
                let mut watched = Watched { waiting: breakable.waits_on(&socket).unwrap(), stream: rustls::StreamOwned::new(tls, socket) };
                breakable.break_off();
                let failed = match writes {
                    true => watched.write_all(b"asked").is_err(),
                    false => watched.read_exact(&mut [0; 4]).is_err(),
                };
                let _ = ended.send((writes, failed));
            });
            assert_eq!(end.recv_timeout(Duration::from_secs(2)), Ok((writes, true)));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
