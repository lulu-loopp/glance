//! WorkBuddy's records, and CodeBuddy's, whose engine it runs (one maker's, their credits one account's): a session's
//! lines in `projects/<project>/<session>.jsonl` of the folder each keeps, and those of the agents it sent out in
//! `<session>/subagents/` beside it, told as the session's own. A request's lines name it (`messageId`), what it spent
//! with one of them (`rawUsage`): its prompt counts what came from the cache among it, its thoughts are among its
//! answer's tokens, and its credits are as the service counted them. A line telling again, in the session's own record,
//! what its agents were charged (`credit-usage`) is not read: their records tell it.

use super::{key, moment, Read, TitleKind, Told, Tokens};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Lines that say anything read here hold one of these words: the rest are not parsed.
const WORTH: [&[u8]; 5] = [b"\"rawUsage\"", b"\"usage\"", b"\"ai-title\"", b"\"custom-title\"", b"\"user\""];

/// The folder records are kept in, by project, in the folder each program keeps.
const PROJECTS: &str = "projects";
/// The folder of a session's agents' records.
const AGENTS: &str = "subagents";

/// Where they keep their records: WorkBuddy's (the edition sold in China, and the one abroad) and CodeBuddy's, each in
/// the user's folder, and in the one its variable names where it is set.
pub(super) fn roots(home: Option<&Path>) -> Vec<PathBuf> {
    let own = [".workbuddy", ".workbuddy-ai", ".codebuddy"].into_iter().filter_map(|name| Some(home?.join(name)));
    let named = ["WORKBUDDY_CONFIG_DIR", "WORKBUDDY_AI_CONFIG_DIR", "CODEBUDDY_CONFIG_DIR"].into_iter().filter_map(|name| std::env::var_os(name)).filter(|dir| !dir.to_string_lossy().trim().is_empty()).map(PathBuf::from);
    own.chain(named).map(|dir| dir.join(PROJECTS)).collect()
}

/// The session the record at `path` is of, and whether it is one of its agents': none where it is no session's (a file
/// kept beside one).
pub(super) fn session_of(path: &Path) -> Option<(String, bool)> {
    let named = |path: &Path| path.file_name().map(|name| name.to_string_lossy().into_owned());
    // (Where the folder is one of a project's: the records' own is over it.)
    let of_a_project = |folder: &Path| folder.parent().and_then(named).as_deref() == Some(PROJECTS);
    if of_a_project(path.parent()?) {
        return path.file_stem().map(|name| (name.to_string_lossy().into_owned(), false));
    }
    let session = path.ancestors().skip(2).find(|folder| folder.parent().is_some_and(of_a_project))?;
    (named(path.ancestors().find(|folder| folder.parent() == Some(session))?).as_deref() == Some(AGENTS)).then(|| named(session)).flatten().map(|session| (session, true))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    role: Option<String>,
    id: Option<String>,
    timestamp: Option<Value>,
    cwd: Option<String>,
    ai_title: Option<String>,
    custom_title: Option<String>,
    content: Option<Value>,
    provider_data: Option<Provided>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provided {
    message_id: Option<String>,
    model: Option<String>,
    request_model_id: Option<String>,
    request_model_name: Option<String>,
    raw_usage: Option<Value>,
    usage: Option<Value>,
}

/// The count at `path` in `usage` (0 where it tells none).
fn count(usage: &Value, path: &[&str]) -> u64 {
    path.iter().try_fold(usage, |value, name| value.get(name)).and_then(Value::as_f64).map_or(0, |count| count.max(0.0) as u64)
}

/// What a request spent as `provided` tells it: its tokens, its prompt (told with what it read from the cache and wrote
/// there among it) less those, and its credits. Told whole (`rawUsage`), else in short (`usage`, no cache told).
fn spent(provided: &Provided) -> Option<(Tokens, f64)> {
    let Some(raw) = provided.raw_usage.as_ref().filter(|raw| raw.is_object()) else {
        let usage = provided.usage.as_ref()?;
        return Some((Tokens { input: count(usage, &["inputTokens"]), output: count(usage, &["outputTokens"]), ..Tokens::default() }, 0.0));
    };
    // (Each told in one place or another, by whose model answered.)
    let either = |paths: &[&[&str]]| paths.iter().map(|path| count(raw, path)).find(|count| *count > 0).unwrap_or(0);
    let prompt = count(raw, &["prompt_tokens"]);
    let output = count(raw, &["completion_tokens"]);
    let cache_read = either(&[&["prompt_cache_hit_tokens"], &["prompt_tokens_details", "cached_tokens"]]).min(prompt);
    let cache_write = either(&[&["prompt_tokens_details", "cached_creation_tokens"], &["prompt_tokens_details", "cache_write_tokens"]]).min(prompt - cache_read);
    let reasoning = either(&[&["completion_thinking_tokens"], &["completion_tokens_details", "reasoning_tokens"]]).min(output);
    let credits = raw.get("credit").and_then(Value::as_f64).filter(|credits| credits.is_finite() && *credits > 0.0).unwrap_or(0.0);
    Some((Tokens { input: prompt - cache_read - cache_write, output, cache_read, cache_write, reasoning }, credits))
}

/// When a line was written (ms since 1970): as a count of ms, or as a time.
fn written(at: &Value) -> Option<u64> {
    at.as_f64().filter(|at| *at > 0.0).map(|at| at as u64).or_else(|| at.as_str().and_then(moment))
}

/// What the user asked in a message's `content`: its first words not put in by the program (a reminder's or a command's,
/// in tags).
fn asked(content: &Value) -> Option<String> {
    let texts: Vec<&str> = match content {
        Value::String(text) => vec![text],
        Value::Array(parts) => parts.iter().filter_map(|part| part.get("text")?.as_str()).collect(),
        _ => Vec::new(),
    };
    texts.into_iter().find(|text| !text.trim().is_empty() && !text.trim_start().starts_with('<')).map(String::from)
}

/// What line `bytes` of a session's record (one of its agents', where `agent`) tells, into `told`. An agent's tells what
/// it spent alone: what it is called and where it works are not the session's.
pub(super) fn line(bytes: &[u8], agent: bool, read: &Read, told: &mut Vec<Told>) {
    let Some(session) = read.session.clone() else { return };
    if !WORTH.iter().any(|word| memchr::memmem::find(bytes, word).is_some()) {
        return;
    }
    let Ok(line) = serde_json::from_slice::<Line>(bytes) else { return };
    if !agent {
        if let Some(folder) = line.cwd.filter(|folder| !folder.is_empty()) {
            told.push(Told::Folder { session: session.clone(), folder });
        }
        match (line.kind.as_deref(), line.role.as_deref()) {
            (Some("custom-title"), _) => super::claude::title(told, session.clone(), line.custom_title, TitleKind::Named),
            (Some("ai-title"), _) => super::claude::title(told, session.clone(), line.ai_title, TitleKind::Titled),
            (Some("message"), Some("user")) => super::claude::title(told, session.clone(), line.content.as_ref().and_then(asked), TitleKind::Asked),
            _ => {}
        }
    }
    // (What the session's agents were charged, told again: their own records tell it.)
    if line.kind.as_deref() == Some("credit-usage") {
        return;
    }
    let Some(provided) = line.provider_data else { return };
    let (Some((tokens, credits)), Some(at)) = (spent(&provided), line.timestamp.as_ref().and_then(written)) else { return };
    if tokens.total() == 0 && credits == 0.0 {
        return;
    }
    // (A request is known by its own id, else its line's, else by its session and when it was made.)
    let id = provided.message_id.filter(|id| !id.is_empty()).or(line.id.filter(|id| !id.is_empty())).unwrap_or_else(|| format!("{session}@{at}"));
    let model = [provided.model, provided.request_model_id, provided.request_model_name].into_iter().flatten().find(|model| !model.is_empty()).unwrap_or_else(|| "unknown".into());
    if credits > 0.0 {
        told.push(Told::Credits { key: key(&["workbuddy-credits", &id]), at, credits });
    }
    if tokens.total() > 0 {
        told.push(Told::Spent { key: key(&["workbuddy", &id]), at, session, model, tokens });
    }
}
