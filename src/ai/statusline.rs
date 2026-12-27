//! Claude's limits as Claude Code tells them to its status line (the way its documentation gives): Glance, asked
//! (`glance.exe --statusline`), is the status line Claude Code runs. It keeps the limits it is told in a folder of
//! Glance's own (see `folder`), read as they are written (see `watch`), and passes what it is told on to the status
//! line it took the place of (another tool's, as claude-hud's), run by the same shell, whose words are shown as they
//! were; with none, it shows nothing.
//!
//! It is put in Claude Code's settings as the AI component's Claude source is switched on, by the user or as Claude
//! Code is first found on this PC (see `App::follow_ai_found`), and taken out as it is switched off, then only (see
//! `follow`): its `statusLine` alone is written there, the rest of the file as it was, and what was there before is
//! kept to be put back.

use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use super::{share, Limit, Tool, Window};

/// The flag Claude Code runs Glance with as its status line.
pub const ASKED: &str = "--statusline";
/// Glance's folder for it (in its local folder): the limits last told, and the status line it took the place of.
const FOLDER: &str = "claude-status";
pub(super) const LIMITS: &str = "limits.json";
const REPLACED: &str = "replaced.json";
/// The setting Claude Code reads its status line from.
const KEY: &str = "statusLine";
/// The id of the limit it tells (of Claude's: see `Limit`).
pub(super) const ID: &str = "claude";
/// The AI component's Claude source, whose switch it follows (see `follow`).
pub const SOURCE: &str = "ai:claude";

/// Glance's folder for what the status line is told.
pub fn folder() -> PathBuf {
    crate::settings::local_dir().join(FOLDER)
}

/// What Claude Code gives its status line, as far as the limits go: they are its session's last answer's, and that
/// answer is dated as its transcript dates it (see `answered`).
#[derive(Deserialize)]
struct Given {
    rate_limits: Option<Rates>,
    transcript_path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Rates {
    five_hour: Option<Rate>,
    seven_day: Option<Rate>,
}

/// How much of a window is used (0 to 100) and when it starts again (seconds since 1970).
#[derive(Deserialize)]
struct Rate {
    used_percentage: f64,
    resets_at: Option<f64>,
}

/// The limit `given` tells at `now`, of an account on `plan`: none where it tells none (an account with no
/// subscription's limits, or a session before its first answer). Each window may be left out (Claude Code drops one as
/// it starts again, and tells none a plan does not have).
fn limit_in(given: Given, plan: Option<String>, now: u64) -> Option<Limit> {
    let rates = given.rate_limits?;
    let windows: Vec<Window> = [(300, rates.five_hour), (10080, rates.seven_day)]
        .into_iter()
        .filter_map(|(minutes, rate)| rate.filter(|rate| rate.used_percentage.is_finite()).map(|rate| Window { minutes, used: share(rate.used_percentage), resets: rate.resets_at.map(|seconds| (seconds * 1000.0) as u64) }))
        .collect();
    (!windows.is_empty()).then(|| Limit { tool: Tool::Claude, id: ID.into(), name: None, plan, windows, balance: None, told: now })
}

/// When the answer whose limits `given` tells was had: its session's last answer in its transcript (milliseconds since
/// 1970). Not when the transcript was last written: a title given, a prompt or what a tool gave back written there
/// since dated an idle session's old limits after a newer answer's of another. None where it names no transcript, that
/// cannot be read, or holds no answer.
fn answered(given: &Given) -> Option<u64> {
    last_answer(given.transcript_path.as_ref()?, READ_BACK)
}

/// How much of a transcript is read at a time from its end, back to its last answer.
const READ_BACK: usize = 64 * 1024;

/// The moment of the last answer in the transcript at `path` (see `claude::answered_at`), read back from its end
/// `chunk` bytes at a time (a transcript runs to gigabytes: its last answer is near its end).
fn last_answer(path: &Path, chunk: usize) -> Option<u64> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut end = file.metadata().ok()?.len();
    // (What of a line runs on from before the part read, to be read with the part before it.)
    let mut carried: Vec<u8> = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(chunk as u64);
        let mut part = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut part).ok()?;
        part.extend_from_slice(&carried);
        end = start;
        // (Whole lines are those after the first line's end, or all of them at the file's start.)
        let whole = match (start, memchr::memchr(b'\n', &part)) {
            (0, _) => 0,
            (_, Some(at)) => at + 1,
            (_, None) => {
                carried = part;
                continue;
            }
        };
        if let Some(at) = part[whole..].split(|byte| *byte == b'\n').rev().find_map(|line| super::claude::answered_at(line.trim_ascii())) {
            return Some(at);
        }
        part.truncate(whole);
        carried = part;
    }
    None
}

/// The limit kept, with when the answer that told it was had (see `answered`).
#[derive(serde::Serialize, Deserialize)]
pub(super) struct Kept {
    pub(super) answered: u64,
    pub(super) limit: Limit,
}

/// Claude Code's account file, as the session that runs its status line has it: in `CLAUDE_CONFIG_DIR` where that is
/// set, else in the user's folder.
fn account_file() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join(".claude.json")),
        None => std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|home| PathBuf::from(home).join(".claude.json")),
    }
}

/// Of Claude Code's account file, the plan alone (nothing else of it is read).
#[derive(Deserialize)]
struct Account {
    #[serde(rename = "oauthAccount")]
    account: Option<Signed>,
}

#[derive(Deserialize)]
struct Signed {
    #[serde(rename = "planDisplayName")]
    plan: Option<String>,
}

/// The plan the account is on as Claude Code names it ("Pro", "Max"), from `text` (its account file): none where it
/// names none.
fn plan_in(text: &[u8]) -> Option<String> {
    serde_json::from_slice::<Account>(text).ok()?.account?.plan.filter(|plan| !plan.trim().is_empty())
}

/// The limit last told, as kept in `folder` (none where none was, or it cannot be read).
pub(super) fn told_in(folder: &Path) -> Option<Limit> {
    kept_in(folder).map(|kept| kept.limit)
}

/// The limit kept in `folder` with when its answer was had (none where none was, or it cannot be read: as one kept
/// before answers were dated).
fn kept_in(folder: &Path) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(folder.join(LIMITS)).ok()?).ok()
}

/// Glance run as Claude Code's status line: the limits it is told kept, and what it is told passed on to the status
/// line it took the place of. Its exit code, that one's (or 0).
pub fn run() -> i32 {
    let mut given = Vec::new();
    if std::io::stdin().read_to_end(&mut given).is_err() {
        return 1;
    }
    let folder = folder();
    let plan = account_file().and_then(|file| std::fs::read(file).ok()).and_then(|text| plan_in(&text));
    keep_told(&given, plan, &folder, crate::station::now_ms());
    // (Run by the line it passed on to, which runs a Glance itself: passed on no more, or neither would end.)
    if std::env::var_os(PASSED_ON).is_some() {
        return 0;
    }
    match (replaced_command(&folder), parent_program()) {
        (Some(command), Some(shell)) => pass_on(&shell, &command, &given),
        _ => 0,
    }
}

/// The limit `given` tells at `now` (of an account on `plan`) kept in `folder`, where it tells one and its answer is
/// no older than the one kept (see `answered`). Each session tells its own last answer's limits, an idle one again as
/// its status line is drawn: the newest answer's are the account's as they are now, whatever they say (less used
/// than before in the same window too, as when its use was put back).
fn keep_told(given: &[u8], plan: Option<String>, folder: &Path, now: u64) {
    let Ok(given) = serde_json::from_slice::<Given>(given) else { return };
    let Some(answered) = answered(&given) else { return };
    let Some(limit) = limit_in(given, plan, now) else { return };
    if kept_in(folder).is_some_and(|kept| kept.answered > answered) {
        return;
    }
    if std::fs::create_dir_all(folder).is_ok() {
        let _ = super::write_whole(folder, LIMITS, &serde_json::to_vec(&Kept { answered, limit }).unwrap_or_default());
    }
}

/// The status line it took the place of, as it was in Claude Code's settings (its JSON as written there; none where
/// there was none), and what was written in its place.
#[derive(serde::Serialize, Deserialize)]
struct Replaced {
    value: Option<String>,
    /// The line written, as it was written, and the settings it was written in (none: a Glance before 0.5.14 kept this,
    /// which did not say).
    #[serde(default)]
    ours: Option<String>,
    #[serde(default)]
    file: Option<PathBuf>,
}

/// The command of the status line it took the place of, where there was one.
fn replaced_command(folder: &Path) -> Option<String> {
    let replaced: Replaced = serde_json::from_slice(&std::fs::read(folder.join(REPLACED)).ok()?).ok()?;
    command_of(&replaced.value?)
}

/// The command a status line (its setting's JSON) runs, where it runs one.
fn command_of(value: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    (value.get("type")?.as_str()? == "command").then_some(())?;
    Some(value.get("command")?.as_str()?.to_string())
}

/// Told to the status line Glance passes on to, and what that runs.
const PASSED_ON: &str = "GLANCE_STATUSLINE_PASSED_ON";

/// `command` run by `shell`, the one that ran Glance (Claude Code runs a status line through Git Bash, or PowerShell
/// where there is none), given `given`, its words going where Glance's would and ending with it (Claude Code ends a
/// status line still at work as a newer is asked for). Its exit code (0 for a shell Claude Code does not run it by).
fn pass_on(shell: &Path, command: &str, given: &[u8]) -> i32 {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    let name = shell.file_stem().map(|stem| stem.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut run = Command::new(shell);
    run.env(PASSED_ON, "1");
    match name.as_str() {
        "bash" | "sh" => run.arg("-c").arg(command),
        "powershell" | "pwsh" => run.args(["-NoProfile", "-Command"]).arg(command),
        "cmd" => run.args(["/d", "/s", "/c"]).raw_arg(format!("\"{command}\"")),
        _ => return 0,
    };
    // (Glance has no console of its own: the shell is given none, its words going where Glance's go.)
    run.creation_flags(CREATE_NO_WINDOW.0);
    let Ok(mut child) = run.stdin(Stdio::piped()).stdout(Stdio::inherit()).stderr(Stdio::inherit()).spawn() else { return 1 };
    ends_with_this(&child);
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(given);
    }
    child.wait().ok().and_then(|status| status.code()).unwrap_or(1)
}

/// `child` (and what it starts) ended as this process ends, however it does.
pub(crate) fn ends_with_this(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
    // (One job for every child this process starts, made as the first is: its handle held till this process ends,
    // which closes it and so ends them. A child that ends leaves it.)
    static JOB: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let job = JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32).is_err() {
            let _ = CloseHandle(job);
            return None;
        }
        Some(job.0 as usize)
    });
    if let Some(job) = *job {
        let _ = unsafe { AssignProcessToJobObject(HANDLE(job as *mut core::ffi::c_void), HANDLE(child.as_raw_handle())) };
    }
}

/// The program of the process that ran this one.
fn parent_program() -> Option<PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    let own = unsafe { GetCurrentProcessId() };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut each = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut parent = None;
    let mut more = unsafe { Process32FirstW(snapshot, &mut each) }.is_ok();
    while more {
        if each.th32ProcessID == own {
            parent = Some(each.th32ParentProcessID);
            break;
        }
        more = unsafe { Process32NextW(snapshot, &mut each) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, parent?) }.ok()?;
    let mut name = [0u16; 1024];
    let mut length = name.len() as u32;
    let found = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(name.as_mut_ptr()), &mut length) };
    let _ = unsafe { CloseHandle(process) };
    found.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(&name[..length as usize])))
}

/// Claude Code's settings file: in the first of `CLAUDE_CONFIG_DIR`'s folders where it is set, else in `.claude` in
/// the user's folder.
#[cfg(not(test))]
fn settings_file() -> Option<PathBuf> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dirs) => std::env::split_paths(&dirs).next()?,
        None => PathBuf::from(std::env::var_os("USERPROFILE")?).join(".claude"),
    };
    Some(dir.join("settings.json"))
}

/// In a test, one in a folder of the test process's own (a test never reads or writes the user's), or where the test says
/// Claude Code keeps it.
#[cfg(test)]
fn settings_file() -> Option<PathBuf> {
    Some(tests::ELSEWHERE.with_borrow(|elsewhere| elsewhere.clone()).unwrap_or_else(|| crate::test_path("claude")).join("settings.json"))
}

/// Whether Claude Code has Git Bash to run its status line with (as it finds it: where `CLAUDE_CODE_GIT_BASH_PATH`
/// says, else beside the Git on the path), else PowerShell.
fn git_bash() -> bool {
    if std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").is_some() {
        return true;
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("git.exe").is_file() && dir.parent().is_some_and(|git| git.join("bin").join("bash.exe").is_file())))
}

/// The command that runs `exe` as the status line, written for the shell that runs it: its path with forward slashes
/// (Git Bash takes backslashes away), quoted where it holds anything but letters, digits and `/._:-`: in single quotes,
/// which either shell takes as they are but for a quote itself (Git Bash's closed and opened again round an escaped
/// one, PowerShell's doubled), and PowerShell runs a quoted path with `&`.
fn command_for(exe: &Path, git_bash: bool) -> String {
    let path = exe.to_string_lossy().replace('\\', "/");
    let plain = path.chars().all(|c| c.is_ascii_alphanumeric() || "/._:-".contains(c));
    match (plain, git_bash) {
        (true, _) => format!("{path} {ASKED}"),
        (false, true) => format!("'{}' {ASKED}", path.replace('\'', r"'\''")),
        (false, false) => format!("& '{}' {ASKED}", path.replace('\'', "''")),
    }
}

/// Whether `command` is, word for word, a line a Glance before 0.5.14 wrote (they did not keep what they wrote): the path of
/// its program as `command_for` writes it, for either shell.
fn older_wrote(command: &str) -> bool {
    let Some(run) = command.strip_suffix(ASKED).and_then(|run| run.strip_suffix(' ')) else { return false };
    // (The path in it, however it is quoted: written again it is the same, or the line is not one path.)
    let unquoted = |run: &str, quote: &str| Some(run.strip_prefix('\'')?.strip_suffix('\'')?.replace(quote, "'"));
    let path = match run.strip_prefix("& ") {
        Some(run) => unquoted(run, "''"),
        None if run.starts_with('\'') => unquoted(run, r"'\''"),
        None => Some(run.to_string()),
    };
    path.is_some_and(|path| {
        let program = Path::new(&path);
        let whole = path.starts_with("//") || path.as_bytes().get(1..3) == Some(b":/".as_slice());
        whole && !path.contains('\\') && program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("glance.exe")) && [true, false].iter().any(|bash| command_for(program, *bash) == command)
    })
}

/// Whose a status line is, as it is found in Claude Code's settings (see `whose`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Whose {
    /// The one Glance wrote, word for word.
    Ours,
    /// Not that one, and it runs a Glance: one the user made of it, or another Glance's.
    RunsGlance,
    Anothers,
}

/// Whose the status line of the setting `value` (its JSON) is, `replaced` being what is kept: asked before anything is
/// written over it, or taken out. Only one Glance wrote, word for word, is its own: the one kept, one that runs this program
/// as it writes it (the power gone before it was kept), or, kept by a Glance that did not say, one as those wrote it.
fn whose(value: &str, replaced: Option<&Replaced>) -> Whose {
    let Some(command) = command_of(value) else { return Whose::Anothers };
    let wrote = replaced.and_then(|replaced| replaced.ours.as_deref()).and_then(command_of);
    let is_kept = match &wrote {
        Some(wrote) => *wrote == command,
        None => replaced.is_some() && older_wrote(&command),
    };
    let runs_this = || std::env::current_exe().is_ok_and(|exe| [true, false].iter().any(|bash| command_for(&exe, *bash) == command));
    if is_kept || runs_this() {
        Whose::Ours
    } else if command.contains(&format!(" {ASKED}")) && command.to_lowercase().contains("glance") || wrote.is_some_and(|wrote| command.contains(&wrote)) {
        Whose::RunsGlance
    } else {
        Whose::Anothers
    }
}

/// How it stands in Claude Code's settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Standing {
    /// Claude Code is not on this PC (it has no settings folder).
    NoClaude,
    Out,
    In,
}

/// What it took the place of, and what it wrote there: none where it is no status line by its own doing.
fn replaced() -> Result<Option<Replaced>, String> {
    crate::kept::json(&folder().join(REPLACED)).map_err(|error| error.to_string())
}

/// How it stands in Claude Code's settings now.
pub fn standing() -> Standing {
    let Some(file) = settings_file() else { return Standing::NoClaude };
    if !file.parent().is_some_and(Path::is_dir) {
        return Standing::NoClaude;
    }
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let line = members(&text).and_then(|(members, _)| members.into_iter().find(|member| member.key == KEY));
    match line.map(|line| whose(&text[line.value], replaced().ok().flatten().as_ref())) {
        Some(Whose::Ours | Whose::RunsGlance) => Standing::In,
        Some(Whose::Anothers) | None => Standing::Out,
    }
}

/// Claude Code's settings brought to the Claude source's switch, `on`, as it is switched (by the user, or on as Claude
/// Code is first found): Glance its status
/// line, where Claude Code is on this PC, switched on (as it runs now, where its program was elsewhere); taken out, the one it took the place of put back, switched off.
/// How it stands then, or why its settings could not be written. (Changed by another as they were written, done again
/// from what they are then, a few times.)
pub fn follow(on: bool) -> Result<Standing, String> {
    for _ in 0..TRIES {
        let done = match (on, standing()) {
            (false, _) => take_out_once(),
            (true, Standing::Out | Standing::In) => put_in(),
            (true, Standing::NoClaude) => Ok(()),
        };
        match done {
            Ok(()) => return Ok(standing()),
            Err(Unwritten::Changed) => continue,
            Err(Unwritten::Failed(error)) => return Err(error),
        }
    }
    Err(CHANGING.into())
}

/// How many times Claude Code's settings are written, changed by another each time as they were (see `write_settings`).
const TRIES: usize = 5;
const CHANGING: &str = "its settings changed each time they were written";

/// Why Claude Code's settings were not written: changed since they were read (by Claude Code, or its user), or not
/// to be written (why).
#[derive(Debug, PartialEq)]
enum Unwritten {
    Changed,
    Failed(String),
}

impl From<String> for Unwritten {
    fn from(why: String) -> Unwritten {
        Unwritten::Failed(why)
    }
}

impl From<&str> for Unwritten {
    fn from(why: &str) -> Unwritten {
        Unwritten::Failed(why.to_string())
    }
}

/// Claude Code's settings at `file` as they are: none where there is no file.
fn read_settings(file: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// `file` where it is, where it, or a folder of its path, is a link.
fn real(file: PathBuf) -> PathBuf {
    std::fs::canonicalize(&file).unwrap_or(file)
}

/// The settings that may hold the line `replaced` is kept of: those it was written in, and those Claude Code keeps now
/// (another folder since, with the line in it where the folder was moved, or copied).
fn places(replaced: Option<&Replaced>) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = replaced.and_then(|replaced| replaced.file.clone()).into_iter().chain(settings_file()).map(real).collect();
    places.dedup();
    places
}

/// Whether `text` is JSON as Claude Code reads its settings (a byte-order mark before it, as some editors write).
fn is_json(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text.strip_prefix('\u{feff}').unwrap_or(text)).is_ok()
}

/// Puts it in Claude Code's settings as its status line, what was there kept to be passed on and put back. There already and
/// written otherwise, as by its program from where it was before, it is written anew, and what it took the place of stays
/// what it is. (One the user made of it stays as they made it, and so does another Glance's: run from it, Glance would pass on
/// to itself.) Settings that are not JSON are not written: what they hold would be lost, and could not be put back.
fn put_in() -> Result<(), Unwritten> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    // (Written where it is, where it is a link.)
    let file = real(settings_file().ok_or("no settings folder")?);
    let replaced = replaced()?;
    let was = read_settings(&file)?;
    let text = was.clone().unwrap_or_else(|| "{}\n".to_string());
    if !is_json(&text) {
        return Err("its settings are not JSON".into());
    }
    let (members, _) = members(&text).ok_or("its settings are not a JSON object")?;
    let had = members.iter().find(|member| member.key == KEY).map(|member| text[member.value.clone()].to_string());
    let is_in = match had.as_deref().map(|had| whose(had, replaced.as_ref())) {
        Some(Whose::RunsGlance) => return Ok(()),
        Some(Whose::Ours) => true,
        Some(Whose::Anothers) | None => false,
    };
    // (Claude Code keeps its settings elsewhere now: what was put in those before is given back there first. What is kept is
    // of the line here, where that went with them.)
    let before = replaced.as_ref().and_then(|replaced| replaced.file.clone()).map(real).filter(|before| *before != file);
    match &before {
        Some(before) if is_in => _ = give_back(before, replaced.as_ref())?,
        Some(_) => take_out_once()?,
        None => {}
    }
    let runs = command_for(&exe, git_bash());
    let is_as_it_runs = is_in && had.as_deref().and_then(command_of).as_ref() == Some(&runs);
    if is_as_it_runs && replaced.as_ref().is_some_and(|replaced| replaced.ours.as_deref().and_then(command_of).as_ref() == Some(&runs) && replaced.file.as_ref() == Some(&file)) {
        return Ok(());
    }
    let value = if is_in { replaced.and_then(|replaced| replaced.value) } else { had.clone() };
    let ours = if is_as_it_runs { had.unwrap_or_default() } else { ours_from(had.as_deref(), &runs) };
    let written = with_member(&text, KEY, Some(&ours)).ok_or("its settings could not be written")?;
    let folder = folder();
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let keeps = || super::write_whole(&folder, REPLACED, &serde_json::to_vec(&Replaced { value: value.clone(), ours: Some(ours.clone()), file: Some(file.clone()) }).unwrap_or_default()).map_err(|error| Unwritten::Failed(error.to_string()));
    // (What was there kept first: the status line is never left without it. One written anew is known by what is kept of the
    // one before till it is written, and as this program's after.)
    if !is_in {
        keeps()?;
    }
    if !is_as_it_runs {
        write_settings(&file, was.as_deref(), &written)?;
    }
    if is_in { keeps() } else { Ok(()) }
}

/// Takes it out of Claude Code's settings, the status line it took the place of put back (where another has not taken
/// its place since), and forgets the limits it was told (see `follow`, done again where its settings changed meanwhile).
pub fn take_out() -> Result<(), String> {
    for _ in 0..TRIES {
        match take_out_once() {
            Ok(()) => return Ok(()),
            Err(Unwritten::Changed) => continue,
            Err(Unwritten::Failed(error)) => return Err(error),
        }
    }
    Err(CHANGING.into())
}

/// As `take_out`, once. Its settings not read (but where there are none), what it took the place of there and not to be read
/// now, or a line there that runs a Glance and is not the one written, that stays as it is, and so does what is kept, which
/// such a line passes on to.
fn take_out_once() -> Result<(), Unwritten> {
    let replaced = replaced()?;
    let places = places(replaced.as_ref());
    if places.is_empty() {
        return Err("no settings folder".into());
    }
    let mut left = false;
    for file in places {
        left |= !give_back(&file, replaced.as_ref())?;
    }
    if left {
        return Err("the status line there runs Glance and is not the one Glance wrote".into());
    }
    let folder = folder();
    let _ = std::fs::remove_file(folder.join(REPLACED));
    let _ = std::fs::remove_file(folder.join(LIMITS));
    Ok(())
}

/// What it took the place of put back in the settings at `file`, where the line there is the one it wrote. False where the
/// line there runs a Glance and is not that one: it is left.
fn give_back(file: &Path, replaced: Option<&Replaced>) -> Result<bool, Unwritten> {
    let Some(text) = read_settings(file)? else { return Ok(true) };
    let (members, _) = members(&text).ok_or("its settings are not a JSON object")?;
    let Some(there) = members.iter().find(|member| member.key == KEY).map(|member| &text[member.value.clone()]) else { return Ok(true) };
    match whose(there, replaced) {
        Whose::Anothers => Ok(true),
        Whose::RunsGlance => Ok(false),
        Whose::Ours => {
            let back = replaced.and_then(|replaced| Some(as_changed(replaced.value.as_deref()?, there, replaced.ours.as_deref())));
            let written = with_member(&text, KEY, back.as_deref()).ok_or("its settings could not be written")?;
            write_settings(file, Some(&text), &written)?;
            Ok(true)
        }
    }
}

/// The setting `had`, as Glance's took its place, to be put back where that, written as `ours`, is `there` now: as it was, and
/// where the user changed another part of it since (its padding, for one), so changed.
fn as_changed(had: &str, there: &str, ours: Option<&str>) -> String {
    let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
    let (Some(serde_json::Value::Object(mut now)), Some(serde_json::Value::Object(was)), Some(before)) = (read(there), ours.and_then(read), read(had)) else { return had.to_string() };
    if now == was || !before.is_object() {
        return had.to_string();
    }
    for part in ["type", "command"] {
        match before.get(part) {
            Some(value) => _ = now.insert(part.into(), value.clone()),
            None => _ = now.remove(part),
        }
    }
    serde_json::to_string_pretty(&now).unwrap_or_default().replace('\n', "\n  ")
}

/// Its status line's setting, written as the setting there was writes it (another's padding and how often it is run
/// again kept), its command `command`: indented as a member of the settings' object is.
fn ours_from(had: Option<&str>, command: &str) -> String {
    let mut value = had.and_then(|had| serde_json::from_str::<serde_json::Value>(had).ok()).filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    value["type"] = "command".into();
    value["command"] = command.into();
    serde_json::to_string_pretty(&value).unwrap_or_default().replace('\n', "\n  ")
}

/// `text` written as Claude Code's settings at `file` in place of `was` (as they were read: none where there was no
/// file), checked to be JSON first; not where they are no longer `was` (`Changed`: Claude Code, or its user, wrote
/// them since they were read, and what they wrote would be lost), to be done again from what they are now.
fn write_settings(file: &Path, was: Option<&str>, text: &str) -> Result<(), Unwritten> {
    if !is_json(text) {
        return Err("its settings would not be JSON".into());
    }
    if read_settings(file)?.as_deref() != was {
        return Err(Unwritten::Changed);
    }
    let (dir, name) = (file.parent().ok_or("no folder")?, file.file_name().ok_or("no name")?.to_string_lossy());
    super::write_whole(dir, &name, text.as_bytes()).map_err(|error| Unwritten::Failed(error.to_string()))
}

/// A member of a JSON object as it is written: where it begins (its key's quote), its key, and where its value is.
#[derive(Debug, PartialEq)]
struct Member {
    start: usize,
    key: String,
    value: Range<usize>,
}

/// The members of the JSON object `text` is (whitespace round it), as written, and where its closing brace is; none
/// where it is not one.
fn members(text: &str) -> Option<(Vec<Member>, usize)> {
    let bytes = text.as_bytes();
    let space = |mut at: usize| {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        at
    };
    // (A byte-order mark before it, as some editors write.)
    let mut at = space(if text.starts_with('\u{feff}') { 3 } else { 0 });
    (bytes.get(at) == Some(&b'{')).then_some(())?;
    at = space(at + 1);
    let mut members = Vec::new();
    if bytes.get(at) == Some(&b'}') {
        return Some((members, at));
    }
    loop {
        let start = at;
        let key_end = value_end(bytes, at)?;
        let key: String = serde_json::from_str(&text[start..key_end]).ok()?;
        at = space(key_end);
        (bytes.get(at) == Some(&b':')).then_some(())?;
        let value_start = space(at + 1);
        let end = value_end(bytes, value_start)?;
        members.push(Member { start, key, value: value_start..end });
        at = space(end);
        match bytes.get(at) {
            Some(b',') => at = space(at + 1),
            Some(b'}') => return Some((members, at)),
            _ => return None,
        }
    }
}

/// Where the JSON value that begins at `at` ends.
fn value_end(bytes: &[u8], at: usize) -> Option<usize> {
    let string_end = |mut at: usize| {
        at += 1;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 2,
                b'"' => return Some(at + 1),
                _ => at += 1,
            }
        }
        None
    };
    match bytes.get(at)? {
        b'"' => string_end(at),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut at = at;
            while at < bytes.len() {
                match bytes[at] {
                    b'"' => {
                        at = string_end(at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            None
        }
        _ => {
            let mut end = at;
            while end < bytes.len() && !matches!(bytes[end], b',' | b'}' | b']') && !bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            (end > at).then_some(end)
        }
    }
}

/// `text` (a JSON object as written) with its member `key` given `value` (JSON as it is to be written), added at its
/// end where it has none, or (no value) taken out; all else as it was written.
fn with_member(text: &str, key: &str, value: Option<&str>) -> Option<String> {
    let (members, close) = members(text)?;
    let at = members.iter().position(|member| member.key == key);
    let written = match (at, value) {
        (Some(at), Some(value)) => format!("{}{value}{}", &text[..members[at].value.start], &text[members[at].value.end..]),
        // Taken out with the comma between it and the next, or else the last's before it.
        (Some(at), None) => match (members.get(at + 1), at.checked_sub(1).map(|before| &members[before])) {
            (Some(next), _) => format!("{}{}", &text[..members[at].start], &text[next.start..]),
            (None, Some(before)) => format!("{}{}", &text[..before.value.end], &text[members[at].value.end..]),
            (None, None) => format!("{}{}", &text[..members[at].start], &text[close..]),
        },
        (None, None) => text.to_string(),
        // Added after the last, indented as the first is (else by two spaces).
        (None, Some(value)) => {
            let key = serde_json::to_string(key).ok()?;
            match members.last() {
                Some(last) => {
                    let line_start = text[..members[0].start].rfind('\n').map_or(0, |at| at + 1);
                    let indent = &text[line_start..members[0].start];
                    let indent = if indent.chars().all(char::is_whitespace) { indent } else { "  " };
                    format!("{},\n{indent}{key}: {value}{}", &text[..last.value.end], &text[last.value.end..])
                }
                None => format!("{}\n  {key}: {value}\n{}", &text[..close].trim_end(), &text[close..]),
            }
        }
    };
    Some(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Claude Code gives its status line: each window's share and when it starts again (seconds, as milliseconds
    /// here); a window left out, left out; none told, none.
    #[test]
    fn reads_the_limits_claude_code_tells() {
        let given = br#"{"model":{"display_name":"Opus"},"rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1738425600},"seven_day":{"used_percentage":41.2,"resets_at":1738857600}}}"#;
        let limit = limit_of(given, None, 7).unwrap();
        assert_eq!((limit.tool, limit.id.as_str(), limit.told), (Tool::Claude, "claude", 7));
        assert_eq!(limit.windows, [Window { minutes: 300, used: 23.5, resets: Some(1_738_425_600_000) }, Window { minutes: 10080, used: 41.2, resets: Some(1_738_857_600_000) }]);
        let given = br#"{"rate_limits":{"seven_day":{"used_percentage":41.2,"resets_at":1738857600}}}"#;
        assert_eq!(limit_of(given, None, 7).unwrap().windows.len(), 1);
        assert!(limit_of(br#"{"model":{}}"#, None, 7).is_none() && limit_of(br#"{"rate_limits":{}}"#, None, 7).is_none() && limit_of(b"not json", None, 7).is_none());
    }

    /// The limit Claude Code's `given` (as it gives it) tells (see `limit_in`).
    fn limit_of(given: &[u8], plan: Option<String>, now: u64) -> Option<Limit> {
        limit_in(serde_json::from_slice::<Given>(given).ok()?, plan, now)
    }

    /// A session's transcript in `folder`, its last answer had `at` (seconds since 1970, within its first day): what it
    /// tells its status line as Claude Code gives it, with `limits` (its `rate_limits`' JSON).
    fn session(folder: &Path, name: &str, at: u64, limits: &str) -> Vec<u8> {
        std::fs::create_dir_all(folder).unwrap();
        let transcript = folder.join(format!("{name}.jsonl"));
        std::fs::write(&transcript, answer(at)).unwrap();
        serde_json::to_vec(&serde_json::json!({"session_id": name, "transcript_path": transcript, "rate_limits": serde_json::from_str::<serde_json::Value>(limits).unwrap()})).unwrap()
    }

    /// An answer's line in a transcript, had `at` (seconds since 1970, within its first day).
    fn answer(at: u64) -> String {
        format!("{{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"{}\",\"message\":{{\"id\":\"m{at}\",\"model\":\"claude-opus-4-7\",\"usage\":{{\"input_tokens\":3,\"output_tokens\":5}}}}}}\n", time(at))
    }

    /// `at` (seconds since 1970, within its first day) as a transcript writes a moment.
    fn time(at: u64) -> String {
        format!("1970-01-01T{:02}:{:02}:{:02}.000Z", at / 3600, at / 60 % 60, at % 60)
    }

    /// A session's answer is dated by its last answer in its transcript, not by what was written there since (a prompt,
    /// what a tool gave back, a title given, an error Claude Code shows as an answer): those dated an idle session's old
    /// limits after a newer answer's of another, and they were kept over it. Read back from its end a little at a time,
    /// lines across where it is read in two are read whole.
    #[test]
    fn an_answer_is_dated_by_the_transcripts_last_answer() {
        let folder = folder().join("dated");
        let _ = std::fs::remove_dir_all(&folder);
        let week = |used: u32| format!(r#"{{"seven_day":{{"used_percentage":{used},"resets_at":1795449600}}}}"#);
        let idle = session(&folder, "idle", 1_000, &week(45));
        keep_told(&idle, None, &folder, 1);
        keep_told(&session(&folder, "busy", 2_000, &week(49)), None, &folder, 2);
        let transcript = folder.join("idle.jsonl");
        let mut file = std::fs::OpenOptions::new().append(true).open(&transcript).unwrap();
        let later = time(3_000);
        write!(file, "{{\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"{later}\",\"message\":{{\"role\":\"user\",\"content\":\"and then?\"}}}}\n{{\"type\":\"custom-title\",\"sessionId\":\"s\",\"customTitle\":\"renamed\"}}\n{{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"{later}\",\"isApiErrorMessage\":true,\"message\":{{\"id\":\"e\",\"model\":\"<synthetic>\",\"usage\":{{\"input_tokens\":0,\"output_tokens\":0}}}}}}\n").unwrap();
        drop(file);
        keep_told(&idle, None, &folder, 3);
        assert_eq!(told_in(&folder).unwrap().windows[0].used, 49.0);
        for chunk in [1, 7, 64, READ_BACK] {
            assert_eq!(last_answer(&transcript, chunk), Some(1_000_000), "{chunk}");
        }
        std::fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(last_answer(&transcript, 7), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The limit told kept in Glance's folder for it, and read from there as it was told; none told, the one kept before
    /// left as it was, and none kept from a telling that names no transcript (no answer to date it by).
    #[test]
    fn keeps_the_limits_it_is_told() {
        let folder = folder().join("keeps");
        let _ = std::fs::remove_dir_all(&folder);
        keep_told(&session(&folder, "a", 1_000, r#"{"five_hour":{"used_percentage":12,"resets_at":1738425600}}"#), None, &folder, 9);
        let kept = told_in(&folder).unwrap();
        assert_eq!((kept.told, kept.windows.as_slice()), (9, [Window { minutes: 300, used: 12.0, resets: Some(1_738_425_600_000) }].as_slice()));
        keep_told(br#"{"model":{}}"#, None, &folder, 10);
        keep_told(br#"{"rate_limits":{"five_hour":{"used_percentage":30,"resets_at":1738425600}}}"#, None, &folder, 11);
        assert_eq!((told_in(&folder).unwrap().told, told_in(&folder).unwrap().windows[0].used), (9, 12.0));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Told by sessions one after another, the limits of the newest answer are kept, whichever session tells them and
    /// whatever they say: a session idle since tells its last answer's again (less used, or more), and is not heard
    /// over the newer; a window used less than before in the same week (its use put back, as a reset the account was
    /// given does) is kept as told by the newest answer; a window that started again is told by the newest answer too.
    /// The plan as told with them.
    #[test]
    fn keeps_the_newest_answers_limits_whichever_session_tells_them() {
        let folder = folder().join("newest");
        let _ = std::fs::remove_dir_all(&folder);
        let week = |used: u32, resets: u64| format!(r#"{{"seven_day":{{"used_percentage":{used},"resets_at":{resets}}}}}"#);
        let used = || told_in(&folder).unwrap().windows.iter().map(|window| (window.used, window.resets)).collect::<Vec<_>>();
        keep_told(&session(&folder, "busy", 2_000, &week(49, 1795449600)), Some("Ultra".into()), &folder, 1);
        keep_told(&session(&folder, "idle", 1_000, &week(45, 1795449600)), Some("Ultra".into()), &folder, 2);
        assert_eq!(used(), [(49.0, Some(1_795_449_600_000))]);
        assert_eq!(told_in(&folder).unwrap().plan.as_deref(), Some("Ultra"));
        // Used up, then put back to 13 in the same week: the newest answer's 13 kept, the idle session's 100 not.
        keep_told(&session(&folder, "busy", 3_000, &week(100, 1795449600)), None, &folder, 3);
        keep_told(&session(&folder, "busy", 4_000, &week(13, 1795449600)), None, &folder, 4);
        assert_eq!(used(), [(13.0, Some(1_795_449_600_000))]);
        keep_told(&session(&folder, "other", 3_500, &week(100, 1795449600)), None, &folder, 5);
        assert_eq!(used(), [(13.0, Some(1_795_449_600_000))]);
        // The idle session answering again: its answer now the newest.
        keep_told(&session(&folder, "idle", 5_000, &week(15, 1795449600)), None, &folder, 6);
        assert_eq!(used(), [(15.0, Some(1_795_449_600_000))]);
        // A new week, then a session idle since the week before telling that one again: the new week kept.
        keep_told(&session(&folder, "busy", 6_000, &week(3, 1796054400)), None, &folder, 7);
        keep_told(&session(&folder, "other", 3_500, &week(95, 1795449600)), None, &folder, 8);
        assert_eq!(used(), [(3.0, Some(1_796_054_400_000))]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The plan from Claude Code's account file, nothing else of it read; none where it names none.
    #[test]
    fn reads_the_plan_from_claude_codes_account_file() {
        let text = br#"{"numStartups":3,"projects":{"E:/x":{"history":[]}},"oauthAccount":{"accountUuid":"made-up","planDisplayName":"Max","organizationType":"claude_max"}}"#;
        assert_eq!(plan_in(text).as_deref(), Some("Max"));
        assert_eq!(plan_in(br#"{"oauthAccount":{"planDisplayName":" "}}"#), None);
        assert_eq!(plan_in(br#"{"numStartups":3}"#), None);
        assert_eq!(plan_in(b"not json"), None);
    }

    /// What it is told passed on whole to the status line it took the place of, by each shell Claude Code may run it
    /// with, that one's exit code its own (the command telling by its exit code that it was given it).
    #[test]
    fn passes_what_it_is_told_on_by_the_shell_that_ran_it() {
        let given = br#"{"model":{"display_name":"Opus"}}"#;
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let powershell = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
        assert_eq!(pass_on(&powershell, "if ([Console]::In.ReadToEnd() -match 'Opus') { exit 7 } else { exit 3 }", given), 7);
        assert_eq!(pass_on(&system.join("cmd.exe"), "findstr /c:\"Opus\" >nul && exit 7 || exit 3", given), 7);
        // (Git Bash, where it is on this PC.)
        let bash = std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|dir| dir.join("bash.exe")).find(|bash| bash.is_file() && !bash.starts_with(&system)));
        if let Some(bash) = bash {
            assert_eq!(pass_on(&bash, "grep -q '\"Opus\"' && exit 7 || exit 3", given), 7);
        }
        assert_eq!(pass_on(Path::new("node.exe"), "exit 7", given), 0);
    }

    /// What the user changed of the status line while it was Glance's stays so as theirs is put back.
    #[test]
    fn what_was_changed_beside_the_command_is_put_back_changed() {
        let had = r#"{"type":"command","command":"mine","padding":1}"#;
        let ours = ours_from(Some(had), "glance.exe --statusline");
        assert_eq!(as_changed(had, &ours, Some(&ours)), had);
        assert_eq!(as_changed(had, &ours, None), had);
        let back: serde_json::Value = serde_json::from_str(&as_changed(had, &ours.replace("\"padding\": 1", "\"padding\": 3"), Some(&ours))).unwrap();
        assert_eq!(back, serde_json::json!({ "type": "command", "command": "mine", "padding": 3 }));
    }

    /// The command that runs Glance as the status line, as each shell takes it.
    #[test]
    fn writes_the_command_for_the_shell_that_runs_it() {
        assert_eq!(command_for(Path::new(r"D:\Glance\glance.exe"), true), "D:/Glance/glance.exe --statusline");
        assert_eq!(command_for(Path::new(r"C:\Program Files\Glance\glance.exe"), true), "'C:/Program Files/Glance/glance.exe' --statusline");
        assert_eq!(command_for(Path::new(r"C:\Program Files\Glance\glance.exe"), false), "& 'C:/Program Files/Glance/glance.exe' --statusline");
        // (A path a shell would take otherwise than it is written, with brackets, a quote or a `$` in it: as it is.)
        let odd = Path::new(r"C:\Users\O'Neil\Glance(test)\$x\glance.exe");
        assert_eq!(command_for(odd, true), r"'C:/Users/O'\''Neil/Glance(test)/$x/glance.exe' --statusline");
        assert_eq!(command_for(odd, false), "& 'C:/Users/O''Neil/Glance(test)/$x/glance.exe' --statusline");
        // (Git Bash, where it is on this PC, takes it as a program it cannot find, 127, not as a command it cannot read.)
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let bash = std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|dir| dir.join("bash.exe")).find(|bash| bash.is_file() && !bash.starts_with(&system)));
        if let Some(bash) = bash {
            assert_eq!(pass_on(&bash, &command_for(odd, true), b"{}"), 127);
        }
        assert_eq!(command_of(r#"{"type":"command","command":"bash -c 'node \"hud.js\"'"}"#).as_deref(), Some("bash -c 'node \"hud.js\"'"));
    }

    /// The settings' status line put in, replacing what was there (its padding kept), or added at the end, and taken
    /// out again; the rest of the file written as it was, to its order, its spacing and what is in its strings.
    #[test]
    fn writes_only_the_status_line_in_claude_codes_settings() {
        let text = "{\n  \"env\": { \"A\": \"{,}\\\"\" },\n  \"statusLine\": {\n    \"type\": \"command\",\n    \"command\": \"bash -c 'hud'\",\n    \"padding\": 1\n  },\n  \"model\": \"opus\"\n}\n";
        let ours = ours_from(Some("{\n    \"type\": \"command\",\n    \"command\": \"bash -c 'hud'\",\n    \"padding\": 1\n  }"), "D:/Glance/glance.exe --statusline");
        let written = with_member(text, KEY, Some(&ours)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
        assert_eq!(parsed["statusLine"]["command"], "D:/Glance/glance.exe --statusline");
        assert_eq!(parsed["statusLine"]["padding"], 1);
        assert!(written.starts_with("{\n  \"env\": { \"A\": \"{,}\\\"\" },\n  \"statusLine\": {") && written.ends_with("},\n  \"model\": \"opus\"\n}\n"), "{written}");
        // (Put back as it was written.)
        let had = &text[members(text).unwrap().0[1].value.clone()];
        assert_eq!(with_member(&written, KEY, Some(had)).unwrap(), text);
        // None there: added after the last, as indented; taken out again, as it was.
        let none = "{\n    \"model\": \"opus\"\n}\n";
        let added = with_member(none, KEY, Some("{ \"type\": \"command\", \"command\": \"x --statusline\" }")).unwrap();
        assert_eq!(added, "{\n    \"model\": \"opus\",\n    \"statusLine\": { \"type\": \"command\", \"command\": \"x --statusline\" }\n}\n");
        assert_eq!(with_member(&added, KEY, None).unwrap(), none);
        // First of several, taken out with the comma after it.
        assert_eq!(with_member("{\"statusLine\": 1, \"a\": 2}", KEY, None).unwrap(), "{\"a\": 2}");
        // An empty object, and one that is not an object.
        let empty = with_member("{}\n", KEY, Some("1")).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&empty).unwrap()["statusLine"], 1);
        assert!(members("[1]").is_none() && members("{\"a\" 1}").is_none());
    }

    /// Claude Code's settings follow the Claude source's switch: turned on, Glance is its status line, the one there
    /// kept and passed on; on again, nothing changes; turned off, the one there before is put back as it was written.
    /// Off, a status line another has put there since is left alone. Where Claude Code is not on the PC, nothing is
    /// written. (The owner, 11-30: switching the source on is asking for its limits, so it connects; no button apart.)
    #[test]
    fn claude_codes_status_line_follows_the_claude_switch() {
        let file = settings_file().unwrap();
        let dir = file.parent().unwrap().to_path_buf();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(follow(true), Ok(Standing::NoClaude));
        assert!(!dir.exists(), "nothing written where Claude Code is not");
        std::fs::create_dir_all(&dir).unwrap();
        let text = "{\n  \"statusLine\": {\n    \"type\": \"command\",\n    \"command\": \"bash -c 'hud'\"\n  },\n  \"model\": \"opus\"\n}\n";
        std::fs::write(&file, text).unwrap();
        let line = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&file).unwrap()).unwrap()["statusLine"]["command"].as_str().unwrap().to_string();
        assert_eq!(follow(true), Ok(Standing::In));
        assert!(line().ends_with(&format!(" {ASKED}")), "{}", line());
        let written = std::fs::read_to_string(&file).unwrap();
        assert_eq!(follow(true), Ok(Standing::In));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), written, "on again, nothing changes");
        assert_eq!(follow(false), Ok(Standing::Out));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "put back as it was written");
        // (Another's put there since: left alone as it is turned off.)
        let others = text.replace("hud", "other");
        std::fs::write(&file, &others).unwrap();
        assert_eq!(follow(false), Ok(Standing::Out));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), others);
        // Settings that are not JSON as Claude Code reads them (a comma before a brace): not written over.
        let broken = "{\"statusLine\":{\"type\":\"command\",\"command\":\"hud\",},\"model\":\"opus\"}";
        std::fs::write(&file, broken).unwrap();
        assert!(follow(true).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        // Changed by another since they were read: not written over, told so.
        std::fs::write(&file, text).unwrap();
        assert_eq!(write_settings(&file, Some("{}"), "{\"a\": 1}"), Err(Unwritten::Changed));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(write_settings(&file, None, "{\"a\": 1}"), Err(Unwritten::Changed), "none read, one there since");
        // Not read as it is taken out (another holding it, here a folder in its place): what Glance took the place
        // of kept, put back once they are read.
        assert_eq!(follow(true), Ok(Standing::In));
        let ours = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(follow(false).is_err());
        assert!(folder().join(REPLACED).exists(), "what it took the place of kept");
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, &ours).unwrap();
        assert_eq!(follow(false), Ok(Standing::Out));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "put back");
        // What it took the place of kept, and not read as it is taken out (a folder in its place again): the settings stay
        // as they are, and it is put back once it is read.
        assert_eq!(follow(true), Ok(Standing::In));
        let (kept, aside) = (folder().join(REPLACED), folder().join("aside"));
        std::fs::rename(&kept, &aside).unwrap();
        std::fs::create_dir(&kept).unwrap();
        assert!(follow(false).is_err() && standing() == Standing::In);
        std::fs::remove_dir(&kept).unwrap();
        std::fs::rename(&aside, &kept).unwrap();
        assert_eq!(follow(false), Ok(Standing::Out));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "the user's own put back");
        a_line_the_user_made_of_it_is_left(&dir);
        its_folder_may_change(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    thread_local! {
        /// The folder Claude Code keeps its settings in, where it is another than the test's first.
        pub(super) static ELSEWHERE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    }

    const MINE: &str = "{\"statusLine\": {\"type\": \"command\", \"command\": \"mine\"}}\n";

    /// As a Glance before 0.5.14 kept what it took the place of.
    fn kept_by_an_older() {
        std::fs::write(folder().join(REPLACED), r#"{"value":"{\"type\": \"command\", \"command\": \"mine\"}"}"#).unwrap();
    }

    /// A line the user made of Glance's is theirs, whether what Glance wrote was kept (it is not the same) or not (no Glance
    /// wrote such a one): nothing is written over it, or taken out of it, and what it took the place of is kept, as the line
    /// passes on to that still. (Part of the test above, whose files these are.)
    fn a_line_the_user_made_of_it_is_left(dir: &Path) {
        let file = dir.join("settings.json");
        let text = || std::fs::read_to_string(&file).unwrap();
        for older in [false, true] {
            std::fs::write(&file, MINE).unwrap();
            assert_eq!(follow(true), Ok(Standing::In));
            if older {
                kept_by_an_older();
            }
            let wrote = text();
            // (Named as Glance is: this test's program is called as its crate is.)
            let made = wrote.replace(ASKED, &format!("{ASKED} | glance-filter"));
            std::fs::write(&file, &made).unwrap();
            let kept = std::fs::read(folder().join(REPLACED)).unwrap();
            assert_eq!(follow(true), Ok(Standing::In));
            assert!(follow(false).is_err() && take_out().is_err(), "told that it is not taken out");
            assert_eq!((text(), std::fs::read(folder().join(REPLACED)).unwrap(), standing()), (made, kept, Standing::In));
            std::fs::write(&file, wrote).unwrap();
            assert_eq!((follow(false), text().as_str()), (Ok(Standing::Out), MINE));
        }
        // One an older Glance wrote from where its program was then: known, written anew as it runs now, and given back.
        let older = "{\"statusLine\": {\"type\": \"command\", \"command\": \"C:/Old/glance.exe --statusline\"}}\n";
        for on_first in [true, false] {
            kept_by_an_older();
            std::fs::write(&file, older).unwrap();
            if on_first {
                assert_eq!((follow(true), replaced_command(&folder()).as_deref()), (Ok(Standing::In), Some("mine")));
                assert!(!text().contains("C:/Old/"), "{}", text());
            }
            assert_eq!(follow(false), Ok(Standing::Out));
            assert!(text().contains("mine") && !text().contains(ASKED), "{}", text());
        }
        // Another Glance's, nothing kept of it here: left.
        std::fs::write(&file, older).unwrap();
        assert!(follow(true) == Ok(Standing::In) && follow(false).is_err() && text() == older);
    }

    /// Claude Code keeping its settings in another folder since: with the line gone there, what it took the place of goes with
    /// it; without it, the settings before are given back what they had, and the new ones' own line is kept.
    fn its_folder_may_change(dir: &Path) {
        let (file, there) = (dir.join("settings.json"), dir.join("elsewhere"));
        std::fs::create_dir_all(&there).unwrap();
        let (moved, theirs) = (there.join("settings.json"), MINE.replace("mine", "theirs"));
        let text = |file: &Path| std::fs::read_to_string(file).unwrap();
        for (goes_with_it, on) in [(true, true), (true, false), (false, true), (false, false)] {
            std::fs::write(&file, MINE).unwrap();
            assert_eq!(follow(true), Ok(Standing::In));
            match goes_with_it {
                true => std::fs::rename(&file, &moved).unwrap(),
                false => std::fs::write(&moved, &theirs).unwrap(),
            }
            ELSEWHERE.set(Some(there.clone()));
            if on {
                assert_eq!((follow(true), replaced_command(&folder()).as_deref()), (Ok(Standing::In), Some(if goes_with_it { "mine" } else { "theirs" })));
            }
            assert_eq!(follow(false), Ok(Standing::Out));
            assert_eq!(text(&moved), if goes_with_it { MINE } else { &theirs }, "{goes_with_it} {on}");
            assert!(goes_with_it || text(&file) == MINE, "{on}");
            ELSEWHERE.set(None);
        }
    }

    /// The lines the Glances before wrote, as each shell took them, and none made otherwise.
    #[test]
    fn the_lines_older_ones_wrote_are_known_word_for_word() {
        for wrote in ["D:/Glance/glance.exe --statusline", "//pc/share/Glance.exe --statusline", "'C:/Program Files/Glance/glance.exe' --statusline", "& 'C:/Program Files/Glance/glance.exe' --statusline", r"'C:/Users/O'\''Neil/glance.exe' --statusline", "& 'C:/Users/O''Neil/glance.exe' --statusline"] {
            assert!(older_wrote(wrote), "{wrote}");
        }
        for made in [
            "D:/Glance/glance.exe --statusline | mine", "D:/Glance/glance.exe  --statusline", "mine; D:/Glance/glance.exe --statusline", r"D:\Glance\glance.exe --statusline", "'D:/Glance/glance.exe' --statusline",
            "& D:/Glance/glance.exe --statusline", "'C:/Program Files/Glance/glance.exe' --statusline; echo 'x' --statusline", "'C:/a b/x' 'C:/glance.exe' --statusline", "D:/hud-for-glance.exe --statusline", "glance.exe --statusline",
            "'C:/Users/O'Neil/glance.exe' --statusline", "bash -c 'node hud.js'",
        ] {
            assert!(!older_wrote(made), "{made}");
        }
    }
}
