//! The phone remote and nearby transfer, as Glance's settings turn them on
//! and off, pair phones with the one and name this PC for the other.
//!
//! Both are another program, `glance-remote.exe` beside this one: it runs as
//! the user (never elevated), answers a paired phone on the local network
//! and devices nearby (see `nearby`), and is the only one of the two to open
//! a port. Glance starts it (through a task of the user's own, which also
//! starts it at sign-in) while either is on, lets it through the firewall as
//! each needs, and asks it for what the settings show: a pairing offered as a
//! QR code, the phones paired, the devices trusted.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT, HLOCAL};
use windows::Win32::Security::AppLocker::{SaferCloseLevel, SaferComputeTokenFromLevel, SaferCreateLevel, SAFER_COMPUTE_TOKEN_FROM_LEVEL_FLAGS, SAFER_LEVELID_NORMALUSER, SAFER_LEVEL_OPEN, SAFER_SCOPEID_USER};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, SDDL_REVISION_1};
use windows::Win32::Security::{
    GetLengthSid, GetSecurityDescriptorDacl, SetTokenInformation, TokenDefaultDacl, TokenIntegrityLevel, TokenOwner, ACL, PSECURITY_DESCRIPTOR, PSID, SAFER_LEVEL_HANDLE, SECURITY_ATTRIBUTES, SID_AND_ATTRIBUTES,
    TOKEN_DEFAULT_DACL, TOKEN_MANDATORY_LABEL, TOKEN_OWNER,
};
use windows::Win32::Storage::FileSystem::ReadFile;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT,
    INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_FORCEOFFFEEDBACK, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::elevation;

/// The port the remote answers on (its own default: see its configuration).
const PORT: u16 = 47631;
/// The firewall rule that lets phones on the local network reach it.
const RULE: &str = "Glance Remote";
/// The firewall rule that lets devices nearby reach it (see `set`).
const NEARBY_RULE: &str = "Glance Nearby";
/// The port devices nearby say they are there on, to all the network (LocalSend's own).
const NEARBY_PORT: u16 = 53317;
/// The ports the helper receives on from devices nearby, the first free of them (its `nearby::OWN_PORTS`).
const NEARBY_OWN_PORTS: &str = "53320-53329";
/// A child program started without a window of its own.
const NO_WINDOW: u32 = 0x0800_0000;
/// Where the app is to be had: the page a phone is sent to by a QR code.
pub const APP_PAGE: &str = "https://glancepc.com/app";

/// The remote's program, if this Glance came with it.
pub fn helper() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.parent()?.join("glance-remote.exe");
    beside.is_file().then_some(beside)
}

/// What the remote in `folder` fetched for this user (OpenRGB, in the
/// user's own folder) taken away again, by that remote, as the user: for
/// the uninstaller, which runs from elsewhere.
pub fn forget_fetched(folder: &Path) {
    let helper = folder.join("glance-remote.exe");
    if helper.is_file() {
        // (And monitors it was keeping dark when it was ended, on again.)
        let _ = asked(&helper, &["restore"]);
        let _ = asked(&helper, &["lights", "forget"]);
    }
}

/// What the remote says, asked with `arguments`. It is asked as the user
/// is without an administrator's rights, as it runs: what it reads and
/// keeps is in the user's own folders, which anything of the user's may
/// have changed, and nothing there is to be acted on with Glance's rights.
fn ask(arguments: &[&str]) -> Option<String> {
    asked(&helper()?, arguments)
}

fn asked(helper: &Path, arguments: &[&str]) -> Option<String> {
    said_plainly(helper, arguments)
}

/// A handle closed when this is let go.
struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// This program's own rights with an administrator's taken from them:
/// those of the same user's ordinary programs, to start another program
/// with. Their standing too ("medium"), and whose what they make is: the
/// user's, to be opened again by the user's programs (what an
/// administrator's program makes is the administrators', by default, and
/// would be closed to the very program that made it).
fn plain_rights() -> Option<Open> {
    unsafe {
        let mut level = SAFER_LEVEL_HANDLE::default();
        SaferCreateLevel(SAFER_SCOPEID_USER, SAFER_LEVELID_NORMALUSER, SAFER_LEVEL_OPEN, &mut level, None).ok()?;
        let mut token = HANDLE::default();
        let computed = SaferComputeTokenFromLevel(level, None, &mut token, SAFER_COMPUTE_TOKEN_FROM_LEVEL_FLAGS(0), None);
        let _ = SaferCloseLevel(level);
        computed.ok()?;
        let token = Open(token);
        let mut medium = PSID::default();
        ConvertStringSidToSidW(w!("S-1-16-8192"), &mut medium).ok()?;
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: medium, Attributes: SE_GROUP_INTEGRITY as u32 } };
        let set = SetTokenInformation(token.0, TokenIntegrityLevel, (&label as *const TOKEN_MANDATORY_LABEL).cast(), size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(medium));
        let _ = LocalFree(Some(HLOCAL(medium.0)));
        set.ok()?;
        let user = elevation::user_sid()?;
        let mut owner = PSID::default();
        ConvertStringSidToSidW(&HSTRING::from(user.as_str()), &mut owner).ok()?;
        let owned = SetTokenInformation(token.0, TokenOwner, (&TOKEN_OWNER { Owner: owner } as *const TOKEN_OWNER).cast(), size_of::<TOKEN_OWNER>() as u32);
        let _ = LocalFree(Some(HLOCAL(owner.0)));
        owned.ok()?;
        // What it makes, open to the user and to Windows itself: as an ordinary program's is.
        let mut described = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(format!("D:(A;;GA;;;{user})(A;;GA;;;SY)")), SDDL_REVISION_1, &mut described, None).ok()?;
        let (mut present, mut defaulted, mut open_to) = (Default::default(), Default::default(), std::ptr::null_mut::<ACL>());
        let opened = GetSecurityDescriptorDacl(described, &mut present, &mut open_to, &mut defaulted).and_then(|()| SetTokenInformation(token.0, TokenDefaultDacl, (&TOKEN_DEFAULT_DACL { DefaultDacl: open_to } as *const TOKEN_DEFAULT_DACL).cast(), size_of::<TOKEN_DEFAULT_DACL>() as u32));
        let _ = LocalFree(Some(HLOCAL(described.0)));
        opened.ok()?;
        Some(token)
    }
}

/// An argument as a command line carries it, for the program started to
/// read back what was meant (as Windows' programs split their command lines).
fn quoted(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        return argument.to_string();
    }
    let mut quoted = String::from('"');
    let mut slashes = 0;
    for letter in argument.chars() {
        match letter {
            '\\' => slashes += 1,
            // (The backslashes before a quote are doubled, and the quote itself escaped.)
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        quoted.push(letter);
    }
    // (As are those before the quote that closes it.)
    quoted.extend(std::iter::repeat_n('\\', slashes));
    quoted.push('"');
    quoted
}

/// The one end of a pipe to hear by, and the other (to be passed on) to say by.
fn pipe() -> Option<(Open, Open)> {
    unsafe {
        let (mut heard, mut said) = (HANDLE::default(), HANDLE::default());
        let passed_on = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: true.into(), ..Default::default() };
        CreatePipe(&mut heard, &mut said, Some(&passed_on), 0).ok()?;
        let (heard, said) = (Open(heard), Open(said));
        // (This end stays here.)
        SetHandleInformation(heard.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).ok()?;
        Some((heard, said))
    }
}

/// All that comes by a pipe, till its other end is closed.
fn all(heard: Open) -> Vec<u8> {
    let mut all = Vec::new();
    let mut some = [0u8; 4096];
    loop {
        let mut read = 0;
        if unsafe { ReadFile(heard.0, Some(&mut some), Some(&mut read), None) }.is_err() || read == 0 {
            return all;
        }
        all.extend_from_slice(&some[..read as usize]);
    }
}

// (A handle is a number: it is the same in whichever thread.)
unsafe impl Send for Open {}

/// What `program` says, run with `arguments` and without an
/// administrator's rights (see `plain_rights`), if it ends well; what it
/// says of why not goes in the log. It is given nothing of this program's
/// but somewhere to say those.
fn said_plainly(program: &Path, arguments: &[&str]) -> Option<String> {
    let (ended, said, wrong) = run_plainly(program, arguments)?;
    if ended != 0 {
        crate::journal::note(format!("the remote, asked to {}: {}", arguments.first().copied().unwrap_or_default(), wrong.trim()));
    }
    (ended == 0).then_some(said)
}

/// `program` run with `arguments` and without an administrator's rights
/// (this program's own, where it has none; else those taken from it): how
/// it ended, what it said, and what it said went wrong. Started so that the
/// pointer does not say a program is starting (as `std::process` would
/// have it), asked again and again as the settings' phone page is used.
fn run_plainly(program: &Path, arguments: &[&str]) -> Option<(u32, String, String)> {
    let rights = if elevation::is_elevated() { Some(plain_rights()?) } else { None };
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let name = wide(&program.display().to_string());
    let mut line = wide(&std::iter::once(quoted(&program.display().to_string())).chain(arguments.iter().map(|argument| quoted(argument))).collect::<Vec<_>>().join(" "));
    let ((heard, said), (heard_wrong, said_wrong)) = (pipe()?, pipe()?);
    unsafe {
        // Of all this program holds open, the program started is given those two ends alone.
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut room = vec![0u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).ok()?;
        let given = [said.0, said_wrong.0];
        let mut process = PROCESS_INFORMATION::default();
        let started = UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(given.as_ptr().cast()), size_of_val(&given), None, None).and_then(|()| {
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // (Asked again and again as the settings' phone page is used: the pointer is not to say a program is starting.)
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_FORCEOFFFEEDBACK;
            startup.StartupInfo.hStdOutput = said.0;
            startup.StartupInfo.hStdError = said_wrong.0;
            startup.lpAttributeList = list;
            let flags = CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
            match &rights {
                Some(rights) => CreateProcessAsUserW(Some(rights.0), PCWSTR(name.as_ptr()), Some(PWSTR(line.as_mut_ptr())), None, None, true, flags, None, None, &startup.StartupInfo, &mut process),
                None => CreateProcessW(PCWSTR(name.as_ptr()), Some(PWSTR(line.as_mut_ptr())), None, None, true, flags, None, None, &startup.StartupInfo, &mut process),
            }
        });
        DeleteProcThreadAttributeList(list);
        started.ok()?;
        let (process, _thread) = (Open(process.hProcess), Open(process.hThread));
        // (Its ends are its alone now: what it says ends when it does.)
        drop((said, said_wrong));
        // (Both heard at once: neither waits on the other being read.)
        let wrong = std::thread::spawn(move || all(heard_wrong));
        let said = all(heard);
        let wrong = wrong.join().unwrap_or_default();
        WaitForSingleObject(process.0, INFINITE);
        let mut ended = 1;
        GetExitCodeProcess(process.0, &mut ended).ok()?;
        Some((ended, String::from_utf8_lossy(&said).into_owned(), String::from_utf8_lossy(&wrong).into_owned()))
    }
}

/// A QR code: its cells, row by row (true, dark), with no margin.
pub struct Code(pub Vec<Vec<bool>>);

fn code(rows: &mut dyn Iterator<Item = &str>) -> Option<Code> {
    let cells: Vec<Vec<bool>> = rows.filter(|row| !row.is_empty()).map(|row| row.bytes().map(|cell| cell == b'1').collect()).collect();
    (!cells.is_empty() && cells.iter().all(|row| row.len() == cells.len())).then_some(Code(cells))
}

/// A pairing offered to one phone: what the remote names it by (to take it back by, see `withdraw`), and the QR code
/// it is scanned as: with the app, or with a phone's camera, which opens the remote's page in its browser (the same
/// code for both).
pub struct Offer {
    pub id: String,
    pub code: Code,
    /// The page the code opens is at this PC's IPv6 address (not its IPv4 one).
    pub v6: bool,
    /// This PC has an IPv6 address beside an IPv4 one: the page may be opened at either.
    pub either: bool,
}

/// How long the remote keeps a pairing offered (as its `OFFERED_FOR`).
pub const OFFER_LASTS: std::time::Duration = std::time::Duration::from_secs(600);

/// A pairing offered to one phone (see `Offer`), for as long as the remote keeps one (`OFFER_LASTS`).
pub fn offer(v6: bool) -> Option<Offer> {
    offered(&ask(if v6 { &["pair", "cells", "v6"] } else { &["pair", "cells"] })?)
}

/// The pairing offered as the remote says it (`pair cells`): its name, the link itself, then the code's rows.
fn offered(said: &str) -> Option<Offer> {
    let mut lines = said.lines();
    let id = lines.next()?.trim().to_string();
    let link = lines.next()?.trim();
    // (Where the page is, in brackets for IPv6, and the other addresses after the `#`, as `a=` and commas.)
    let v6 = link.split("://").nth(1).is_some_and(|rest| rest.starts_with('['));
    let others = link.split_once('#').map_or("", |(_, said)| said).split('&').find_map(|field| field.strip_prefix("a=")).unwrap_or("");
    let either = others.split(',').any(|other| other.contains(':') != v6 && !other.is_empty());
    Some(Offer { id, code: code(&mut lines)?, v6, either })
}

/// Takes back the pairing offered of name `id` (see `offer`), where no phone has taken it yet.
pub fn withdraw(id: &str) {
    let _ = ask(&["pair", "withdraw", id]);
}

/// The QR code that holds `text`.
pub fn code_of(text: &str) -> Option<Code> {
    code(&mut ask(&["qr", text])?.lines())
}

/// The QR code that sends a phone to where the app is to be had.
pub fn app_code() -> Option<Code> {
    code_of(APP_PAGE)
}

/// Whether there is an OpenRGB for the remote to set the lights by.
pub fn lights() -> bool {
    ask(&["lights", "there"]).is_some_and(|said| said.trim() == "there")
}

/// Fetches OpenRGB for the remote (some twenty megabytes, from its own
/// project), or takes the one fetched away: whether there is one then.
/// Takes as long as the fetching does.
pub fn set_lights(on: bool) -> bool {
    ask(&["lights", if on { "fetch" } else { "forget" }]).is_some_and(|said| said.lines().last().is_some_and(|last| last.trim() == "there"))
}

/// Whether the remote asks an OpenRGB run with an administrator's rights (see `openrgb`), and starts none of its own.
pub fn lights_raised() -> bool {
    ask(&["lights", "raised"]).is_some_and(|said| said.trim() == "raised")
}

/// OpenRGB run with an administrator's rights, or as the remote runs it: the release fetched for that first (some
/// twenty megabytes), then the remote told, and the sensors asked. Whether it is so then. Takes as long as that does.
pub fn raise_lights(on: bool) -> bool {
    use crate::link::Switch;
    if !on {
        // (Still run, by another of Glance's processes it was not asked of: as it was.)
        if crate::source::switch(Switch::RaisedLights, false) {
            return true;
        }
        return ask(&["lights", "lower"]).is_none_or(|said| said.trim() != "plain");
    }
    if !ask(&["lights", "raise"]).is_some_and(|said| said.lines().last().is_some_and(|last| last.trim() == "raised")) {
        return false;
    }
    let raised = crate::source::switch(Switch::RaisedLights, true);
    if !raised {
        let _ = ask(&["lights", "lower"]);
    }
    raised
}

/// Whether the remote puts the screens out with their signal kept (each
/// monitor turned off by itself, or covered in black) rather than as
/// Windows does, by stopping the signal to them all.
pub fn screens_kept() -> bool {
    ask(&["screens"]).is_some_and(|said| said.trim() == "kept")
}

/// Has the remote put the screens out that way, or Windows' own: which it then does.
pub fn keep_screens(kept: bool) -> bool {
    ask(&["screens", if kept { "kept" } else { "signal" }]).is_some_and(|said| said.trim() == "kept")
}

/// Asks the remote that listens on this PC what a phone would (`method`
/// and `path`, with `body` where it sends one): how the PC is then, as a
/// phone is answered; none where the remote did not do it or does not
/// answer.
pub fn said(method: &str, path: &str, body: &str) -> Option<serde_json::Value> {
    let answer = ask(&["ask", method, path, body])?;
    let mut lines = answer.lines();
    (lines.next()?.trim() == "200").then(|| serde_json::from_str(lines.next()?).ok()).flatten()
}

/// What the remote finds on this PC (its lights, its monitors, what else
/// it can set), as lines for a report; none where this Glance has no remote.
pub fn report() -> Option<String> {
    ask(&["report"])
}

/// A phone paired with: what the remote tells it from the others by, what it calls itself, whether it may control
/// this PC, whether what it sends is taken without asking, and whether it is a phone's browser (paired by the remote's
/// page: it sends and is sent while the page is open, see `nearby::web_page`).
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    pub id: String,
    pub name: String,
    pub control: bool,
    pub files: bool,
    pub web: bool,
}

/// What a paired phone may do, each by a switch of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum May {
    /// Control this PC (off, it only reads how the PC is).
    Control,
    /// Send without being asked about.
    Files,
}

/// The phone the remote tells from the others by `id` let do `what`, or not (`on`).
pub fn let_phone(id: &str, what: May, on: bool) {
    let what = match what {
        May::Control => "control",
        May::Files => "files",
    };
    let _ = ask(&["phone", id, what, if on { "on" } else { "off" }]);
}

/// The phones paired with, as the remote keeps them (pairings offered and not yet taken are not among them).
pub fn phones() -> Vec<Phone> {
    let kept = remote_config();
    let config: Option<serde_json::Value> = kept.and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| serde_json::from_str(&text).ok());
    let Some(list) = config.as_ref().and_then(|config| config.get("phones")).and_then(|phones| phones.as_array()) else { return Vec::new() };
    phones_of(list)
}

/// The phones paired with among `list` (as the remote keeps them): what is not said of one, as a phone paired before
/// it was said is (it may do both, and is no browser).
fn phones_of(list: &[serde_json::Value]) -> Vec<Phone> {
    let text = |phone: &serde_json::Value, name: &str| phone.get(name).and_then(|value| value.as_str()).unwrap_or_default().to_string();
    let flag = |phone: &serde_json::Value, name: &str, unsaid: bool| phone.get(name).and_then(serde_json::Value::as_bool).unwrap_or(unsaid);
    list.iter()
        .filter(|phone| phone.get("offered_till").is_none_or(|till| till.is_null()))
        .map(|phone| Phone { id: text(phone, "id"), name: text(phone, "name"), control: flag(phone, "control", true), files: flag(phone, "files", true), web: flag(phone, "web", false) })
        .filter(|phone| !phone.id.is_empty())
        .collect()
}

/// Where the remote keeps what it was told for this user, the phones paired among it.
pub fn remote_config() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|roaming| PathBuf::from(roaming).join("dev.weiyi.glance.remote").join("config.json"))
}

/// When the remote last wrote what it keeps (a phone paired or unpaired among it); none where it keeps nothing.
pub fn phones_written() -> Option<std::time::SystemTime> {
    std::fs::metadata(remote_config()?).and_then(|meta| meta.modified()).ok()
}

/// Unpairs the phone the remote tells from the others by `id`.
pub fn unpair(id: &str) {
    let _ = ask(&["unpair", id]);
}

/// Windows' own `netsh`, from where Windows keeps it (and from nowhere
/// else that a program of that name might have been put).
fn netsh() -> PathBuf {
    let mut folder = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
    PathBuf::from(String::from_utf16_lossy(&folder[..length.min(folder.len())])).join("netsh.exe")
}

fn firewall(arguments: &[&str]) -> bool {
    Command::new(netsh()).args(["advfirewall", "firewall"]).args(arguments).creation_flags(NO_WINDOW).output().is_ok_and(|done| done.status.success())
}

/// The firewall closed to the remote and nearby transfer again: for the uninstaller.
pub fn forget() {
    for rule in [RULE, NEARBY_RULE] {
        firewall(&["delete", "rule", &format!("name={rule}")]);
    }
}

/// The remote running, if it is on: asked of it as Glance starts. On a laptop, where the sensors run no OpenRGB (see
/// `openrgb::runs_on`), a remote told to ask theirs (by an earlier Glance) runs its own again: else it would start none,
/// and set no lights.
pub fn keep() {
    if let Some(helper) = helper() {
        if lowered_as_glance_starts(crate::laptop::this_machine(), lights_raised) {
            let _ = ask(&["lights", "lower"]);
        }
        elevation::run_remote(&helper);
    }
}

/// Whether the remote is told, as Glance starts, to run its own OpenRGB again: on a `laptop`, where it was told to ask
/// the one the sensors run (`raised` says, asked of it on a laptop alone).
fn lowered_as_glance_starts(laptop: bool, raised: impl FnOnce() -> bool) -> bool {
    laptop && raised()
}

/// Whether the remote is on: its helper started at sign-in, by this account's task, for phones to control this PC.
pub fn on() -> bool {
    running() && kept_flags().0
}

/// Whether paired devices may control this PC, phones and PCs alike, as the helper keeps its switch now.
pub fn control_allowed() -> bool {
    kept_flags().0
}

/// Whether nearby transfer is on: the helper started at sign-in, by this account's task, for devices nearby.
pub fn nearby_on() -> bool {
    running() && kept_flags().1
}

/// Whether the helper runs to send to devices nearby while it does not receive (see `nearby::want_to_send`).
pub fn sending_on() -> bool {
    running() && kept_flags().2
}

/// Whether this account's task starts the helper beside this Glance.
fn running() -> bool {
    helper().is_some_and(|helper| elevation::remote_enabled(&helper))
}

/// What the helper keeps of what it runs for, as it starts: phones controlling this PC (unless told otherwise, they
/// do), nearby transfer receiving (unless told so, not), and nearby transfer run to send alone (unless told so, not).
fn kept_flags() -> (bool, bool, bool) {
    let config: Option<serde_json::Value> = remote_config().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| serde_json::from_str(&text).ok());
    flags_of(config.as_ref())
}

fn flags_of(config: Option<&serde_json::Value>) -> (bool, bool, bool) {
    let flag = |at: &str, unsaid: bool| config.and_then(|config| config.pointer(at)).and_then(serde_json::Value::as_bool).unwrap_or(unsaid);
    (flag("/remote", true), flag("/nearby/on", false), flag("/nearby/send", false))
}

/// Whether the helper runs nearby transfer for PCs paired (or removed and still to be told so), as it keeps them.
fn pcs_kept() -> bool {
    let config: Option<serde_json::Value> = remote_config().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| serde_json::from_str(&text).ok());
    crate::pcs::kept_in(config.as_ref())
}

/// The helper settled as what it runs for is kept now (a PC paired, removed here or by it, or its removal told it): the
/// firewall opened for it as that needs (see `opened`), and the helper let go of where it runs for nothing. It is not
/// started anew (it takes nothing new: its PCs are its own to keep), nor started where it does not run (a PC is paired
/// while it runs). Needs the rights the helper's task and the firewall want: see `source::settle`.
pub fn settle() {
    let Some(helper) = helper() else { return };
    if !elevation::remote_enabled(&helper) {
        return;
    }
    let (remote, nearby, send) = kept_flags();
    let pcs = pcs_kept();
    let (phones, devices) = opened(remote, nearby, send, pcs);
    open_firewall(&helper, phones, devices);
    if !(remote || nearby || send || pcs) {
        elevation::set_remote(&helper, false);
        // (Ended while it kept the screens dark its own way, it has not put them back: it is asked to now.)
        let _ = asked(&helper, &["restore"]);
    }
}

/// Whether the helper ran for PCs (see `pcs_kept`) when the helper last told its devices: none, not told yet.
static PCS_SEEN: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// The helper told its devices (as it pairs a PC, removes one, is told one removed it, or tells one its removal): where
/// whether it runs for PCs is not as last seen (first seen, or changed), it is settled (see `settle`), by the sensors'
/// rights.
pub fn follow_pcs() {
    let now = pcs_kept();
    let was = PCS_SEEN.lock().unwrap().replace(now);
    if settles(was, now) {
        std::thread::spawn(crate::source::settle);
    }
}

/// Whether the helper is settled, it having run for PCs as `was` (none: not seen yet) and running for them as `now`.
fn settles(was: Option<bool>, now: bool) -> bool {
    was != Some(now)
}

/// Turns the remote on or off (see `set`): whether it is on then.
pub fn turn(on: bool) -> bool {
    set(Some(on), None, None).0
}

/// Turns nearby transfer on or off (see `set`): whether it is on then.
pub fn turn_nearby(on: bool) -> bool {
    set(None, Some(on), None).1
}

/// Turns the helper's running to send to devices nearby on or off (see `set`): whether it runs for that then.
pub fn turn_sending(on: bool) -> bool {
    set(None, None, Some(on)).2
}

/// The firewall opened for the helper at `helper` as it serves phones (`phones`: paired ones control it, ask how it is
/// and send to it, and new ones pair with it, while the remote or nearby receiving is on) and devices nearby (`nearby`,
/// receiving or sending), and closed for what it does not do (see `set`): each rule made anew, as it is now.
fn open_firewall(helper: &Path, phones: bool, nearby: bool) {
    for (rule, wanted) in [(RULE, phones), (NEARBY_RULE, nearby)] {
        open_rule(helper, rule, wanted);
    }
}

/// One of its rules made anew, open where `wanted`.
fn open_rule(helper: &Path, rule: &str, wanted: bool) {
    let (program, name) = (format!("program={}", helper.display()), format!("name={rule}"));
    // (Whatever rule of that name there was goes first: one, and current.)
    firewall(&["delete", "rule", &name]);
    if !wanted {
        return;
    }
    let open = |protocol: &str, port: Option<&str>, from: &str| {
        let port = port.map(|port| format!("localport={port}"));
        let mut arguments = vec!["add", "rule", &name, "dir=in", "action=allow", protocol];
        arguments.extend(port.as_deref());
        arguments.extend([from, "profile=any", &program]);
        firewall(&arguments);
    };
    if rule == RULE {
        // (What phones ask of it, from any address: a phone on another network, as across a campus, reaches it by
        // its IPv6 address, and nothing is done for one that does not sign with a key it paired by. Their looking
        // for it when its address has changed: the local network's alone, as that is where it is looked for.)
        open("protocol=TCP", Some(&PORT.to_string()), "remoteip=any");
        open("protocol=UDP", Some(&PORT.to_string()), "remoteip=localsubnet");
    } else {
        // (What devices send and ask of it: from any address on its own ports, from the local network on another
        // it receives on where all of those were taken; and their saying they are there.)
        open("protocol=TCP", Some(NEARBY_OWN_PORTS), "remoteip=any");
        open("protocol=TCP", None, "remoteip=localsubnet");
        open("protocol=UDP", Some(&NEARBY_PORT.to_string()), "remoteip=localsubnet");
    }
}

/// The firewall opened as the helper runs now (see `open_firewall`), its rules made anew as this Glance makes them: as
/// the sensors start (they have the rights), so that rules an earlier Glance made are this one's once it is installed.
pub fn keep_firewall() {
    let Some(helper) = helper() else { return };
    let (remote, nearby, send) = kept_flags();
    let running = elevation::remote_enabled(&helper);
    let (phones, devices) = opened(remote, nearby, send, pcs_kept());
    open_firewall(&helper, running && phones, running && devices);
}

/// Which of the helper's firewall rules are open (see `open_firewall`) while it runs for phones (`remote`), for
/// devices nearby to send to it (`nearby`) and to send to them (`send`), and for PCs paired (`pcs`): phones' while
/// any of the first three is (what this PC sends a paired phone it does not reach is held for the phone to take over
/// what they are paired by), devices' while it receives or sends, or a PC is paired (they view each other on the
/// nearby ports).
fn opened(remote: bool, nearby: bool, send: bool, pcs: bool) -> (bool, bool) {
    (remote || nearby || send, nearby || send || pcs)
}

/// The helper of this PC, and what it wants of Windows.
trait Helping {
    /// One of its firewall rules made anew, open where `wanted`.
    fn open(&self, rule: &str, wanted: bool);
    /// Whether it runs now, and nearby transfer in it where `nearby` (it goes on without where that could not start).
    fn runs(&self, nearby: bool) -> bool;
    /// It stopped, and run anew where `on`: whether it is on then.
    fn run_anew(&self, on: bool) -> bool;
}

/// Whether nearby transfer runs in the helper, as it says (its `nearby::run::said_to_run`).
fn nearby_runs() -> bool {
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, windows::core::w!("Local\\dev.weiyi.glance.remote.nearby")) }.map(Open).is_ok()
}

struct Installed<'a>(&'a Path);

impl Helping for Installed<'_> {
    fn open(&self, rule: &str, wanted: bool) {
        open_rule(self.0, rule, wanted);
    }

    fn runs(&self, nearby: bool) -> bool {
        // (Of this Glance: one its task runs from elsewhere is run from here instead.)
        elevation::remote_enabled(self.0) && elevation::remote_runs() && (!nearby || nearby_runs())
    }

    fn run_anew(&self, on: bool) -> bool {
        elevation::set_remote(self.0, on)
    }
}

/// `helper`, which ran for `was` (phones, receiving, sending) and for PCs paired where `pcs`, run for `now`, as it was told,
/// its two firewall rules open as `wanted` (see `opened`): whether it is on then. One that runs goes on running where it
/// does as much then: only whether phones control this PC, and whether nearby transfer runs, are taken as it starts, the
/// rest is looked at as it is wanted. Run anew, it would end what goes on with the PCs paired (a transfer, a view), and no
/// longer know the devices it heard. Its firewall rules that stay as they are are left alone then, for the same reason.
fn run_for(helper: &impl Helping, was: (bool, bool, bool), now: (bool, bool, bool), pcs: bool, wanted: (bool, bool)) -> bool {
    let taken = |(remote, nearby, send): (bool, bool, bool)| (remote, nearby || send || pcs);
    let on = now.0 || now.1 || now.2 || pcs;
    let goes_on = on && taken(was) == taken(now) && helper.runs(taken(now).1);
    let open = opened(was.0, was.1, was.2, pcs);
    for (rule, open, wanted) in [(RULE, open.0, wanted.0), (NEARBY_RULE, open.1, wanted.1)] {
        if !goes_on || open != wanted {
            helper.open(rule, wanted);
        }
    }
    goes_on || helper.run_anew(on)
}

/// The helper set to run for phones (`remote`), for devices nearby to send to it (`nearby`), and to send to devices
/// nearby while they may not (`send`), each as asked, or else as it is: told what it runs for, the firewall opened for
/// it as each needs (closed as none does): to every address for phones while any is on (paired by a key, from another
/// network too, by IPv6: see `opened`), and for what devices send and ask on the helper's own nearby ports (a device added by its address may be on another
/// network, as across a campus: what a device not trusted sends is asked about, wherever it is), and to the local
/// network on any other it receives on and for their saying they are there,
/// and its task run while any is on (see `run_for`), else stopped and gone. Whether each is on then.
fn set(remote: Option<bool>, nearby: Option<bool>, send: Option<bool>) -> (bool, bool, bool) {
    let Some(helper) = helper() else { return (false, false, false) };
    let running = elevation::remote_enabled(&helper);
    let kept = kept_flags();
    let (remote, nearby, send) = (remote.unwrap_or(running && kept.0), nearby.unwrap_or(running && kept.1), send.unwrap_or(running && kept.2));
    let word = |on: bool| if on { "on" } else { "off" };
    let _ = asked(&helper, &["remote", word(remote)]);
    let _ = asked(&helper, &["nearby", word(nearby)]);
    let _ = asked(&helper, &["nearby", "send", word(send)]);
    // (Run for the PCs paired too: they view this PC, and it them, while nothing else is on.)
    let pcs = pcs_kept();
    let (phones, devices) = opened(remote, nearby, send, pcs);
    let is_on = run_for(&Installed(&helper), kept, (remote, nearby, send), pcs, (phones, devices));
    // Ended while it kept the screens dark its own way, it has not put them back: it is asked to now.
    if !is_on {
        let _ = asked(&helper, &["restore"]);
    }
    let kept = kept_flags();
    (is_on && kept.0, is_on && kept.1, is_on && kept.2)
}

/// Nearby transfer as the helper keeps it (see its `nearby`), what the settings show of it: what this PC is called (to
/// phones and devices nearby alike), the devices trusted, whether devices not trusted are turned away rather than
/// asked about.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Nearby {
    pub name: String,
    pub trusted: Vec<Trusted>,
    pub others_refused: bool,
    /// The devices added by their addresses (see `nearby::add`).
    pub added: Vec<Added>,
    /// The Glance PCs paired with this one, in the order they were paired.
    pub paired: Vec<crate::pcs::Paired>,
}

/// A device added by its address (on another network, say, where it is not found nearby): its certificate's
/// fingerprint, what it calls itself and what it is, the addresses it is reached at (the one that last answered first),
/// and since when it is added (seconds since 1970).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Added {
    pub fingerprint: String,
    pub alias: String,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub glance: bool,
    pub addresses: Vec<std::net::SocketAddr>,
    pub since: u64,
}

/// A device whose files are taken without asking: its certificate's fingerprint, what it calls itself, what it is,
/// since when it is trusted (seconds since 1970; none known: 0), and the paired phone it is trusted by, where one told it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Trusted {
    pub fingerprint: String,
    pub alias: String,
    pub kind: Option<String>,
    pub since: u64,
    pub phone: Option<String>,
    /// It said it is Glance's (a PC's or a phone's), not only LocalSend's.
    pub glance: bool,
}

/// The devices trusted, as the helper keeps them (read where it keeps them, not asked: none kept, none).
pub fn trusted_kept() -> Vec<Trusted> {
    let config: Option<serde_json::Value> = remote_config().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| serde_json::from_str(&text).ok());
    trusted_of(config.as_ref())
}

fn trusted_of(config: Option<&serde_json::Value>) -> Vec<Trusted> {
    config.and_then(|config| config.pointer("/nearby/trusted")).and_then(|trusted| serde_json::from_value(trusted.clone()).ok()).unwrap_or_default()
}

/// Nearby transfer as the helper keeps it, once it is told `words` (see its `nearby`: `name NAME`, `forget
/// FINGERPRINT`, `drop FINGERPRINT`, `others ask|refuse`), none where it cannot be asked.
pub fn nearby(words: &[&str]) -> Option<Nearby> {
    let said = ask(&std::iter::once("nearby").chain(words.iter().copied()).collect::<Vec<_>>())?;
    serde_json::from_str(&said).ok()
}

/// Tells the helper the most one sending to this PC may be (bytes; each of its files too): what the station has room
/// for. Whether it was told.
pub fn nearby_most(bytes: u64) -> bool {
    let bytes = bytes.to_string();
    ask(&["nearby", "most", &bytes, &bytes]).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the helper runs for, as it keeps it: phones control this PC unless it was told otherwise, and nearby
    /// transfer receives, or runs to send alone, only where it was told so.
    #[test]
    fn the_helper_runs_for_phones_unless_told_otherwise() {
        let flags = |text: &str| flags_of(serde_json::from_str::<serde_json::Value>(text).ok().as_ref());
        assert_eq!(flags_of(None), (true, false, false));
        assert_eq!(flags("{}"), (true, false, false));
        assert_eq!(flags(r#"{"remote": false, "nearby": {"on": true}}"#), (false, true, false));
        assert_eq!(flags(r#"{"nearby": {"alias": "Desk"}}"#), (true, false, false));
        assert_eq!(flags(r#"{"remote": false, "nearby": {"on": false, "send": true}}"#), (false, false, true));
    }

    /// The devices trusted are read as the helper keeps them, what else it keeps of them passed over; none kept, none.
    #[test]
    fn the_devices_trusted_are_read_as_the_helper_keeps_them() {
        let config: serde_json::Value = serde_json::from_str(r#"{"nearby": {"on": true, "trusted": [{"fingerprint": "CD", "alias": "Fold", "kind": "mobile", "last": 5, "since": 9, "phone": "p1", "glance": true}]}}"#).unwrap();
        let trusted = trusted_of(Some(&config));
        assert_eq!(trusted.len(), 1);
        assert_eq!((trusted[0].fingerprint.as_str(), trusted[0].phone.as_deref(), trusted[0].glance), ("CD", Some("p1"), true));
        assert!(trusted_of(None).is_empty());
        assert!(trusted_of(Some(&serde_json::json!({"remote": true}))).is_empty());
    }

    /// Nearby transfer as the helper says it (see `run::said` there).
    #[test]
    fn nearby_transfer_is_read_as_the_helper_says_it() {
        let said = r#"{"on":true,"send":false,"name":"DESKTOP-7K2QM","fingerprint":"AB","port":53317,"trusted":[{"fingerprint":"CD","alias":"Galaxy Z Fold6","kind":"mobile","last":0,"since":1762905600,"phone":"p1"},{"fingerprint":"EF","alias":"MacBook","kind":"desktop","last":0,"since":0}],"others_refused":true}"#;
        let nearby: Nearby = serde_json::from_str(said).unwrap();
        assert_eq!(nearby.name, "DESKTOP-7K2QM");
        assert!(nearby.others_refused);
        assert_eq!(nearby.trusted.len(), 2);
        assert_eq!((nearby.trusted[0].phone.as_deref(), nearby.trusted[0].since), (Some("p1"), 1762905600));
        assert_eq!(nearby.trusted[1].phone, None);
    }

    /// The phones paired, as the remote keeps them: an offer not taken is none, and a phone paired before its switches
    /// were kept may do both and is no browser.
    #[test]
    fn phones_are_read_with_what_they_may_do() {
        let list: Vec<serde_json::Value> = serde_json::from_str(r#"[{"id":"a","name":"Fold"},{"id":"b","name":"iPhone (web)","control":false,"files":false,"web":true},{"id":"c","offered_till":99}]"#).unwrap();
        let phones = phones_of(&list);
        assert_eq!(phones.len(), 2);
        assert!(phones[0].control && phones[0].files && !phones[0].web);
        assert!(!phones[1].control && !phones[1].files && phones[1].web);
    }

    /// On a laptop, a remote told to ask an OpenRGB the sensors run (which they run on no laptop) is told to run its
    /// own again as Glance starts. Elsewhere it is not asked.
    #[test]
    fn a_laptops_remote_runs_its_own_lights_program() {
        assert!(lowered_as_glance_starts(true, || true));
        assert!(!lowered_as_glance_starts(true, || false));
        assert!(!lowered_as_glance_starts(false, || panic!("asked on a desktop")));
    }

    /// A helper that is none: whether it runs, how far the transfer going on in it is (ended with it), and what was asked of
    /// Windows for it.
    struct Pretended {
        transfer: std::cell::Cell<Option<u32>>,
        runs: std::cell::Cell<bool>,
        nearby: std::cell::Cell<bool>,
        asked: std::cell::RefCell<Vec<String>>,
    }

    impl Pretended {
        fn new(runs: bool) -> Pretended {
            Pretended { transfer: std::cell::Cell::new(runs.then_some(0)), runs: std::cell::Cell::new(runs), nearby: std::cell::Cell::new(runs), asked: Default::default() }
        }

        /// Run for `now`, having run for `was`: what was asked of Windows for it, the transfer a little further where it goes on.
        fn runs_for(&self, was: (bool, bool, bool), now: (bool, bool, bool), pcs: bool) -> Vec<String> {
            assert_eq!(run_for(self, was, now, pcs, opened(now.0, now.1, now.2, pcs)), now.0 || now.1 || now.2 || pcs);
            self.transfer.set(self.transfer.get().map(|done| done + 1));
            self.asked.take()
        }
    }

    impl Helping for Pretended {
        fn open(&self, rule: &str, wanted: bool) {
            self.asked.borrow_mut().push(format!("{rule} {}", if wanted { "open" } else { "closed" }));
        }

        fn runs(&self, nearby: bool) -> bool {
            self.runs.get() && (!nearby || self.nearby.get())
        }

        fn run_anew(&self, on: bool) -> bool {
            self.asked.borrow_mut().push(if on { "run anew" } else { "ended" }.into());
            self.transfer.set(None);
            self.runs.set(on);
            self.nearby.set(on);
            on
        }
    }

    const NOTHING: (bool, bool, bool) = (false, false, false);
    const SENDING: (bool, bool, bool) = (false, false, true);

    /// What goes on with a PC paired goes on as a page that lists the devices nearby opens and once it was left, receiving
    /// turned on and off meanwhile. The phones' rule alone is opened, and closed, with it.
    #[test]
    fn a_transfer_with_a_paired_pc_goes_on_as_devices_are_looked_for() {
        let helper = Pretended::new(true);
        let (open, closed) = (format!("{RULE} open"), format!("{RULE} closed"));
        assert_eq!(helper.runs_for(NOTHING, SENDING, true), [open.clone()], "the page opens");
        assert_eq!(helper.runs_for(SENDING, NOTHING, true), [closed.clone()], "it was left");
        assert_eq!(helper.runs_for(NOTHING, (false, true, false), true), [open]);
        assert_eq!(helper.runs_for((false, true, false), NOTHING, true), [closed]);
        assert_eq!(helper.transfer.get(), Some(4));
        // (Phones controlling this PC, both rules are open already.)
        assert!(helper.runs_for((true, false, false), (true, false, true), true).is_empty());
        assert_eq!(helper.transfer.get(), Some(5));
    }

    /// What it takes as it starts, it is run anew for: nearby transfer to run or to run no longer, phones to control this
    /// PC or not. So is one that does not run, though it is to.
    #[test]
    fn the_helper_is_run_anew_for_what_it_takes_as_it_starts() {
        let (phones, devices) = (|on: bool| format!("{RULE} {}", if on { "open" } else { "closed" }), |on: bool| format!("{NEARBY_RULE} {}", if on { "open" } else { "closed" }));
        let anew = "run anew".to_string();
        let ran = |was, now, pcs| Pretended::new(true).runs_for(was, now, pcs);
        assert_eq!(ran((true, false, false), (true, false, true), false), [phones(true), devices(true), anew.clone()]);
        assert_eq!(ran((true, false, true), (true, false, false), false), [phones(true), devices(false), anew.clone()]);
        assert_eq!(ran(NOTHING, (true, false, false), true), [phones(true), devices(true), anew.clone()]);
        assert_eq!(ran((true, false, false), NOTHING, true), [phones(false), devices(true), anew.clone()]);
        assert_eq!(ran(SENDING, NOTHING, false), [phones(false), devices(false), "ended".to_string()]);
        assert_eq!(Pretended::new(false).runs_for(NOTHING, SENDING, true), [phones(true), devices(true), anew.clone()]);
        // (One that runs, its nearby transfer not: that could not start as the helper did.)
        let without = Pretended::new(true);
        without.nearby.set(false);
        assert_eq!(without.runs_for(NOTHING, SENDING, true), [phones(true), devices(true), anew]);
        assert_eq!(without.runs_for(SENDING, NOTHING, true), [phones(false)]);
    }

    /// A PC that only sends nearby opens its phones' rule too: what it sends a paired phone it does not reach is held
    /// for the phone to take over what they are paired by, from another network as much as this one.
    #[test]
    fn sending_alone_lets_phones_ask_for_what_is_held() {
        assert_eq!(opened(false, false, true, false), (true, true));
        assert_eq!(opened(true, false, false, false), (true, false));
        assert_eq!(opened(false, true, false, false), (true, true));
        assert_eq!(opened(false, false, false, false), (false, false));
    }

    /// A PC paired, nothing else on, keeps the nearby ports open (the PCs view each other there), and the phones'
    /// rule shut: whether the firewall is set as Glance starts or as a switch is turned.
    #[test]
    fn a_pc_paired_alone_keeps_the_nearby_ports_open() {
        assert_eq!(opened(false, false, false, true), (false, true));
        assert_eq!(opened(true, false, false, true), (true, true));
    }

    /// The helper is settled as Glance first hears its devices (what it runs for may have changed while Glance was
    /// away), and after as whether it runs for PCs changes (the last PC removed, its removal told, a first PC paired),
    /// not as it tells its devices otherwise.
    #[test]
    fn the_helper_is_settled_as_what_it_runs_for_pcs_changes() {
        assert!(settles(None, false) && settles(None, true));
        assert!(settles(Some(true), false) && settles(Some(false), true));
        assert!(!settles(Some(true), true) && !settles(Some(false), false));
    }

    #[test]
    fn a_pairing_offered_is_read_with_its_name() {
        let offer = offered("3f2a9c
http://10.0.0.19:7311/#k=ab&n=PC
110
011
101
").unwrap();
        assert_eq!(offer.id, "3f2a9c");
        assert_eq!(offer.code.0, vec![vec![true, true, false], vec![false, true, true], vec![true, false, true]]);
        assert!(!offer.v6 && !offer.either, "at IPv4, with no other address");
        // At which address the page is, and whether it could be at the other kind (the addresses after the `#`).
        let read = |link: &str| offered(&format!("id\n{link}\n1\n")).map(|offer| (offer.v6, offer.either)).unwrap();
        assert_eq!(read("http://10.0.0.19:47631/#k=ab&n=PC&a=2601:40f::5b68,192.168.56.1"), (false, true));
        assert_eq!(read("http://10.0.0.19:47631/#k=ab&n=PC&a=192.168.56.1"), (false, false));
        assert_eq!(read("http://[2601:40f::5b68]:47631/#k=ab&n=PC&a=10.0.0.19"), (true, true));
        assert_eq!(read("http://[2601:40f::5b68]:47631/#k=ab&n=PC"), (true, false));
        assert!(offered("3f2a9c
http://10.0.0.19:7311/
").is_none(), "an offer with no code is none");
    }

    #[test]
    fn arguments_are_carried_as_windows_reads_them_back() {
        assert_eq!(quoted("pair"), "pair");
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("a b"), "\"a b\"");
        assert_eq!(quoted("C:\\Program Files\\"), "\"C:\\Program Files\\\\\"");
        assert_eq!(quoted("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert!(netsh().is_file());
    }

    /// The remote asked as the user is without an administrator's rights
    /// (to be run elevated, where that is another thing than this
    /// program's own rights): it answers, and what it keeps stays the user's.
    #[test]
    #[ignore = "needs administrator rights and the phone remote installed"]
    fn the_remote_is_asked_without_an_administrators_rights() {
        let helper = std::env::current_exe().unwrap().ancestors().find_map(|folder| Some(folder.join("run").join("glance-remote.exe")).filter(|helper| helper.is_file())).expect("a remote built beside");
        let said = said_plainly(&helper, &["qr", "a b"]).expect("an answer");
        assert!(code(&mut said.lines()).is_some(), "{said}");
        assert!(said_plainly(&helper, &["report"]).is_some_and(|said| said.contains("version")));
        // And what is started so stands as the user's ordinary programs do ("medium", not "high").
        let standing = said_plainly(&netsh().with_file_name("whoami.exe"), &["/groups"]).expect("an answer");
        assert!(standing.contains("S-1-16-8192") && !standing.contains("S-1-16-12288"), "{standing}");
    }

    #[test]
    fn a_code_is_square_or_none() {
        let read = code(&mut "101\n010\n111\n".lines()).unwrap();
        assert_eq!(read.0, [[true, false, true], [false, true, false], [true, true, true]]);
        assert!(code(&mut "101\n01\n".lines()).is_none());
        assert!(code(&mut "".lines()).is_none());
    }
}

#[cfg(test)]
mod quiet_tests {
    /// A program started as the helper is, its output read back.
    #[test]
    fn runs_a_program_quietly() {
        let cmd = std::path::PathBuf::from(std::env::var("ComSpec").unwrap());
        let (ended, said, _) = super::run_plainly(&cmd, &["/c", "echo", "heard"]).expect("started");
        assert_eq!((ended, said.trim()), (0, "heard"));
    }
}
