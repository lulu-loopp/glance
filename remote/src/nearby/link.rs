//! What tells Glance and asks it: two pipes of Glance's (it serves them, for this user alone), one each way, a JSON
//! line to each message (one way each, as a pipe opened so is read or written by one thread at a time). With no
//! Glance running, nothing is told, and nobody is asked: no answer.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use super::{Answer, Asked, Event, Told, Unreplied, ASKED_FOR};

/// How often Glance's pipes are looked for while it is not there.
const LOOKED_FOR_EVERY: Duration = Duration::from_secs(2);
/// How long a pipe of Glance's that is there and busy is waited for (ms).
const BUSY_FOR: u32 = 2000;

/// What Glance asks of this helper.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    /// The user's answer to `ask` number `id`.
    Answer { id: u64, take: bool, #[serde(default)] trust: bool },
    /// Glance's reply to `question` number `id`.
    Reply { id: u64, reply: serde_json::Value },
    /// Send `files` to the device `to` (its fingerprint), as sending `job`.
    Send { job: u64, to: String, files: Vec<Outgoing> },
    Cancel { job: u64 },
    /// The PIN the device of sending `job` asked for (see `send::State::Pin`).
    Pin { job: u64, pin: String },
    /// Announce this PC (Glance is about to show the devices nearby), and say which they are now.
    Announce,
    /// Trust the device found nearby whose fingerprint is `fingerprint`, once it is reached pinned to it (told as
    /// `Event::Trusted`).
    Trust { fingerprint: String },
    /// Add the device at `address` (an IP address, with a port or not), as asking `job` (told as `Event::Added`).
    Add { job: u64, address: String },
    /// Pair with the Glance PC whose fingerprint is `fingerprint` (found nearby, or added by its address), as pairing
    /// `job` (told as `Event::Pairing`; given up as `Cancel`).
    Pair { job: u64, fingerprint: String },
    /// The digits of pairing `job` confirmed by the user.
    PairConfirm { job: u64 },
    /// The user's answer to the pairing `id` asked of this PC (`Event::PairAsked`).
    PairAnswer { id: String, allow: bool },
    /// The paired PC whose fingerprint is `fingerprint` removed, and told so.
    Unpair { fingerprint: String },
    /// View the paired PCs `pcs` (their fingerprints), and no other (told as `Event::Machine`, `Samples`, `Viewing`).
    View { pcs: Vec<String> },
    /// Say hello to each paired PC now (told as `Event::Hello`).
    Hello,
    /// While this PC is watched (`Event::Watched`): its hardware and interval, its samples (its history, then each
    /// new one), and its history told whole.
    Machine { info: serde_json::Value, interval_ms: u64 },
    Samples { samples: Vec<serde_json::Value> },
    HistoryDone,
    /// While this PC is watched: the folders its storage component tells the sizes of, as Glance tells them (told
    /// again as they change).
    Folders { folders: serde_json::Value },
    /// Search the paired PCs `pcs` (their fingerprints) for `search` (as `/search` takes it), as search `job`: every
    /// older search given up (told as `Event::Found`, `Unsearched`).
    Search { job: u64, pcs: Vec<String>, search: serde_json::Value },
    /// Quick look at the file at `path` of the paired PC `pc`, its picture `side` at most (told as `Event::Looked`).
    Look { job: u64, pc: String, path: String, side: u64 },
    /// Fetch the file or folder at `path` of the paired PC `pc` (told as `Event::Listed`, then, once it goes on,
    /// `Fetching`, `Fetched` or `Unfetched`).
    Fetch { job: u64, pc: String, path: String },
    /// Ask the paired PC `pc` what its disk organizer shows (`ask` as `/disk` takes it), as `job` (told as
    /// `Event::DiskRead`, `DiskUnread`).
    Disk { job: u64, pc: String, ask: serde_json::Value },
    /// Ask the paired PC `pc` what its history shows (`ask` as `/history` takes it), as `job` (told as
    /// `Event::HistoryRead`, `HistoryUnread`).
    History { job: u64, pc: String, ask: serde_json::Value },
    /// Fetch `job`, listed, goes on.
    FetchGo { job: u64 },
    /// Fetch `job` stopped: nothing of it kept.
    StopFetch { job: u64 },
    /// Control what plays on the paired PC `pc` or its volume (`act` as `/control` takes it), as `job` (told as
    /// `Event::Controlled`).
    Control { job: u64, pc: String, act: serde_json::Value },
    /// Ask the phone's page of the paired PC `pc` (`ask` as `/page` takes it), as `job`, in turn with its controls
    /// (told as `Event::Paged`).
    Page { job: u64, pc: String, ask: serde_json::Value },
    /// Ask the paired PC `pc` its sound's outputs and programs (`ask` as `/sound` takes it), as `job` (told as
    /// `Event::SoundRead`, `SoundUnread`).
    Sound { job: u64, pc: String, ask: serde_json::Value },
    /// Set the paired PC's output played on or a program's level or mute (`set` as `/sound/set` takes it), as `job`,
    /// in turn with its controls (told as `Event::SoundRead`, `SoundUnread`).
    SoundSet { job: u64, pc: String, set: serde_json::Value },
}

/// Something to be sent, and the name the device is told: a file where it is (a folder's files named by their places
/// in it, "folder/inner/file", as LocalSend names them), or words (sent as LocalSend sends text: a text "file" whose
/// words are its preview, a message where they go alone, the name told only where they are kept as a file).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Outgoing {
    File { path: PathBuf, name: String },
    Words { words: String, name: String },
}

pub struct Link {
    /// Where what Glance is told is written, while it is there.
    up: Mutex<Option<std::fs::File>>,
    /// The asks not answered yet, and the questions not replied to.
    pending: Mutex<HashMap<u64, mpsc::Sender<Answer>>>,
    questions: Mutex<HashMap<u64, mpsc::Sender<serde_json::Value>>>,
    next: AtomicU64,
}

/// The pipe of Glance's this user's helper is told by (`down`) or tells by: named for this user, as Glance names it.
pub fn pipe(down: bool) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\dev.weiyi.glance.nearby.{}.{}", user_sid().unwrap_or_default(), if down { "down" } else { "up" }))
}

/// This process's user, as a SID's text.
fn user_sid() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut size = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        let mut buffer = vec![0u64; size as usize / 8 + 1];
        let got = GetTokenInformation(token, TokenUser, Some(buffer.as_mut_ptr().cast()), size, &mut size);
        let _ = CloseHandle(token);
        got.ok()?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

/// Glance's pipes, opened: the one it is told by, and the one it tells by. Not there, no reason; another than
/// Glance's program beside this one serving them, why they are not kept to.
fn glances() -> Result<(std::fs::File, std::fs::File), Option<String>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_PIPE_BUSY, HANDLE};
    use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
    // Glance allowed to learn who this is, never to act as it (SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION).
    const IDENTIFICATION_ONLY: u32 = 0x0011_0000;
    // A pipe there and busy (Glance waits on the one and then on the other, so the other is busy till Glance has the
    // one, and a pipe let go of is till Glance waits on it again) is waited for, and opened then.
    let open = |name: PathBuf, access: u32| {
        let opening = || std::fs::OpenOptions::new().access_mode(access).security_qos_flags(IDENTIFICATION_ONLY).open(&name);
        match opening() {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                let _ = unsafe { WaitNamedPipeW(&HSTRING::from(name.as_os_str()), BUSY_FOR) };
                opening()
            }
            opened => opened,
        }
    };
    // Only as much as each end needs, and Glance gives no more: writing data (FILE_WRITE_DATA | FILE_READ_ATTRIBUTES |
    // SYNCHRONIZE), and reading (FILE_GENERIC_READ).
    let up = open(pipe(false), 0x0010_0082).map_err(|_| None)?;
    // (The one opened and not the other: why, as it is not how Glance serves them.)
    let down = open(pipe(true), 0x0012_0089).map_err(|error| Some(format!("the one it is told by not opened ({error})")))?;
    let server = |file: &std::fs::File| {
        use std::os::windows::io::AsRawHandle;
        let mut process = 0u32;
        unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle()), &mut process) }.ok().map(|()| process)
    };
    let (Some(one), Some(other)) = (server(&up), server(&down)) else { return Err(Some("who serves them was not told".into())) };
    if one != other {
        return Err(Some(format!("two processes serve them, {one} and {other}")));
    }
    if !runs_glance(one) {
        return Err(Some(format!("process {one}, serving them, is not Glance beside this helper")));
    }
    Ok((up, down))
}

/// Whether process `number` runs the Glance beside this helper (both paths resolved, or not).
fn runs_glance(number: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, number) }) else { return false };
    let mut path = vec![0u16; 1024];
    let mut length = path.len() as u32;
    let read = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut length) };
    let _ = unsafe { CloseHandle(process) };
    if read.is_err() {
        return false;
    }
    let theirs = PathBuf::from(String::from_utf16_lossy(&path[..length as usize]));
    let Some(ours) = std::env::current_exe().ok().and_then(|helper| Some(helper.parent()?.join("glance.exe"))) else { return false };
    matches!((std::fs::canonicalize(ours), std::fs::canonicalize(theirs)), (Ok(a), Ok(b)) if a == b)
}

impl Link {
    /// Looks for Glance's pipes (a thread), keeps to them while they are there, and hands what Glance asks to `asked`,
    /// `linked` told as Glance comes (true) and goes (false).
    pub fn start(asked: impl Fn(Command) + Send + Sync + 'static, linked: impl Fn(bool) + Send + Sync + 'static) -> Arc<Link> {
        let link = Arc::new(Link { up: Mutex::new(None), pending: Mutex::default(), questions: Mutex::default(), next: AtomicU64::new(1) });
        let keeping = link.clone();
        // (Why the pipes were last not kept to: noted once, not each time they are looked for.)
        let mut noted = None;
        std::thread::spawn(move || loop {
            let (up, down) = match glances() {
                Ok(both) => both,
                Err(why) => {
                    // (Not there is how it is most of the time: nothing to note.)
                    if why.is_some() && why != noted {
                        crate::journal::note(format!("nearby: Glance's pipes not kept to: {}", why.as_deref().unwrap_or_default()));
                    }
                    noted = why;
                    std::thread::sleep(LOOKED_FOR_EVERY);
                    continue;
                }
            };
            noted = None;
            crate::journal::note("nearby: Glance is there to tell");
            *keeping.up.lock().unwrap() = Some(up);
            linked(true);
            for line in BufReader::new(down).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Command>(&line) {
                    Ok(Command::Answer { id, take, trust }) => {
                        if let Some(waiting) = keeping.pending.lock().unwrap().remove(&id) {
                            let _ = waiting.send(Answer { take, trust });
                        }
                    }
                    Ok(Command::Reply { id, reply }) => {
                        if let Some(waiting) = keeping.questions.lock().unwrap().remove(&id) {
                            let _ = waiting.send(reply);
                        }
                    }
                    Ok(command) => asked(command),
                    Err(error) => crate::journal::note(format!("nearby: Glance said what is not understood ({error})")),
                }
            }
            // Gone: nothing is told till it is there again, and what was being asked has no answer.
            *keeping.up.lock().unwrap() = None;
            keeping.pending.lock().unwrap().clear();
            keeping.questions.lock().unwrap().clear();
            linked(false);
            crate::journal::note("nearby: Glance is gone");
            std::thread::sleep(LOOKED_FOR_EVERY);
        });
        link
    }

    /// Writes `line` to Glance, if it is there.
    fn write(&self, line: &serde_json::Value) -> bool {
        let mut up = self.up.lock().unwrap();
        let Some(pipe) = up.as_mut() else { return false };
        let written = write_line(pipe, line);
        if written.is_err() {
            *up = None;
        }
        written.is_ok()
    }
}

/// `line` in one write. (Written as it is put into words, each word and number of it would be a write to the pipe of its
/// own: a PC's readings of the last minutes are over a hundred thousand, everything else there is to tell waiting.)
fn write_line(pipe: &mut impl Write, line: &serde_json::Value) -> std::io::Result<()> {
    pipe.write_all(format!("{line}\n").as_bytes())
}

impl Told for Link {
    fn ask(&self, asked: &Asked) -> Option<Answer> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (answered, answer) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, answered);
        if !self.write(&json!({ "kind": "ask", "id": id, "from": asked.from, "files": asked.files })) {
            self.pending.lock().unwrap().remove(&id);
            return None;
        }
        let answer = answer.recv_timeout(ASKED_FOR).ok();
        if answer.is_none() {
            self.pending.lock().unwrap().remove(&id);
            // (Glance's notice of it is taken back.)
            self.write(&json!({ "kind": "unasked", "id": id }));
        }
        answer
    }

    fn withdraw(&self) {
        let pending: Vec<(u64, mpsc::Sender<Answer>)> = self.pending.lock().unwrap().drain().collect();
        for (id, waiting) in pending {
            let _ = waiting.send(Answer::default());
            self.write(&json!({ "kind": "unasked", "id": id }));
        }
    }

    fn tell(&self, event: Event) {
        self.write(&serde_json::to_value(event).expect("an event is written"));
    }

    fn question(&self, question: &serde_json::Value, within: Duration) -> Result<serde_json::Value, Unreplied> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (replied, reply) = mpsc::channel();
        self.questions.lock().unwrap().insert(id, replied);
        // (Glance lets go of what it found after the time it is told, by this PC's clock, which they share: however late
        // it reads the question, it does nothing for it after that.)
        let until_ms = super::pcs::now_ms() + within.as_millis() as u64;
        if !self.write(&json!({ "kind": "question", "id": id, "question": question, "until_ms": until_ms })) {
            self.questions.lock().unwrap().remove(&id);
            return Err(Unreplied::NoGlance);
        }
        let reply = reply.recv_timeout(within).map_err(|error| match error {
            // (The link gone meanwhile: what it waited for went with it.)
            mpsc::RecvTimeoutError::Disconnected => Unreplied::NoGlance,
            mpsc::RecvTimeoutError::Timeout => Unreplied::Late,
        });
        self.questions.lock().unwrap().remove(&id);
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line is one write, however much is in it.
    #[test]
    fn a_line_is_written_at_once() {
        struct Writes(Vec<Vec<u8>>);
        impl Write for Writes {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.push(bytes.to_vec());
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writes = Writes(Vec::new());
        let line = json!({ "kind": "samples", "samples": vec![json!({ "cpu": [1.5, null], "t": 7 }); 1000] });
        write_line(&mut writes, &line).unwrap();
        assert_eq!(writes.0, [format!("{line}\n").into_bytes()]);
    }

    /// What Glance tells it to send (as Glance's `nearby::send_line` writes it) is read: each file where it is, and
    /// the name the device is told, and words as they are.
    #[test]
    fn a_sending_glance_asks_for_is_read() {
        let line = r#"{"files":[{"name":"trip/a.jpg","path":"C:\\Users\\me\\trip\\a.jpg"},{"name":"周四开会.txt","words":"周四开会"}],"job":3,"kind":"send","to":"AB12"}"#;
        match serde_json::from_str::<Command>(line).unwrap() {
            Command::Send { job, to, files } => {
                assert_eq!((job, to.as_str()), (3, "AB12"));
                assert_eq!(files, [Outgoing::File { path: PathBuf::from(r"C:\Users\me\trip\a.jpg"), name: "trip/a.jpg".into() }, Outgoing::Words { words: "周四开会".into(), name: "周四开会.txt".into() }]);
            }
            other => panic!("read as {other:?}"),
        }
    }
}
