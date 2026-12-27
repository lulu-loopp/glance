use super::*;
use std::io::Write as _;

/// A folder of this test's own (made empty).
fn folder(name: &str) -> PathBuf {
    let dir = crate::test_path(&format!("ai-test-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn append(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

/// The moment `ms` (since 1970) as the tools write it ("2026-11-18T12:00:00.000Z").
pub(super) fn stamp(ms: u64) -> String {
    let (days, of_day) = ((ms / DAY_MS) as i64, ms % DAY_MS);
    let date = crate::todo::Day::from_number(days);
    let (hour, minute, second, milli) = (of_day / 3_600_000, of_day / 60_000 % 60, of_day / 1000 % 60, of_day % 1000);
    format!("{:04}-{:02}-{:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z", date.year, date.month, date.day)
}

/// 2026-11-18 12:00 UTC.
const NOON: u64 = 1_795_003_200_000;

/// A line of Claude Code's: the model's response `id` to request `request` in `session` at `time`, as it spent.
fn claude(session: &str, id: &str, request: &str, time: &str, model: &str, input: u64, output: u64, read: u64, write: u64) -> String {
    format!(
        r#"{{"type":"assistant","sessionId":"{session}","requestId":"{request}","timestamp":"{time}","cwd":"E:\\work","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},"output_tokens":{output},"cache_creation_input_tokens":{write},"cache_read_input_tokens":{read},"cache_creation":{{"ephemeral_5m_input_tokens":0}}}}}}}}"#
    ) + "\n"
}

fn spent(ledger: &Ledger) -> Vec<(Tool, String, Tokens)> {
    ledger.spent_between(0, u64::MAX / 2)
}

#[test]
fn counts_each_claude_response_once_however_many_lines_and_files_hold_it() {
    let dir = folder("claude-once");
    let a = dir.join("projects").join("E--work").join("one.jsonl");
    // (A response written in two lines, each with its whole usage, and another in a subagent's file.)
    append(&a, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00.000Z", "claude-opus-5-5", 10, 20, 300, 40));
    append(&a, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:01.000Z", "claude-opus-5-5", 10, 20, 300, 40));
    append(&a, &claude("s1", "msg_2", "req_2", "2026-11-18T11:20:00.000Z", "claude-opus-5-5", 1, 2, 3, 4));
    // (Claude Code's own error, shown as a response: it spent nothing.)
    append(&a, &claude("s1", "msg_3", "req_3", "2026-11-18T11:21:00.000Z", "<synthetic>", 0, 0, 0, 0));
    // (A resumed session: what came before copied into its own file.)
    let b = dir.join("projects").join("E--work").join("two.jsonl");
    append(&b, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00.000Z", "claude-opus-5-5", 10, 20, 300, 40));
    append(&b, &claude("s2", "msg_4", "req_4", "2026-11-18T11:40:00.000Z", "claude-sonnet-5-5", 5, 6, 7, 8));
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&[(Tool::Claude, dir.join("projects"))], NOON));
    assert_eq!(
        spent(&ledger),
        vec![
            (Tool::Claude, "claude-opus-5-5".to_string(), Tokens { input: 11, output: 22, cache_read: 303, cache_write: 44, reasoning: 0 }),
            (Tool::Claude, "claude-sonnet-5-5".to_string(), Tokens { input: 5, output: 6, cache_read: 7, cache_write: 8, reasoning: 0 }),
        ]
    );
    let sessions = ledger.sessions_since(0);
    assert_eq!(sessions.iter().map(|session| (session.id.as_str(), session.folder.as_deref(), session.spent_between(0, NOON))).collect::<Vec<_>>(), [("s2", Some("E:\\work"), 26), ("s1", Some("E:\\work"), 380)]);
    // (Read again unchanged: nothing new.)
    assert!(!ledger.refresh(&[(Tool::Claude, dir.join("projects"))], NOON));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reads_only_whole_lines_and_what_was_added_since() {
    let dir = folder("claude-grows");
    let file = dir.join("p").join("s.jsonl");
    let line = claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 1, 1, 1);
    let (head, tail) = line.split_at(40);
    append(&file, head);
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    assert!(spent(&ledger).is_empty(), "a line half written is not read");
    append(&file, tail);
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 4);
    append(&file, &claude("s1", "msg_2", "req_2", "2026-11-18T11:05:00Z", "claude-opus-5-5", 2, 2, 2, 2));
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 12);
    // (Written anew, shorter: read from its start, what was counted not counted again.)
    std::fs::write(&file, claude("s1", "msg_2", "req_2", "2026-11-18T11:05:00Z", "claude-opus-5-5", 2, 2, 2, 2)).unwrap();
    ledger.refresh(&roots, NOON);
    assert_eq!(spent(&ledger)[0].2.total(), 12);
    let _ = std::fs::remove_dir_all(dir);
}

/// A record written anew longer than it was read (a session compacted, then gone on with while Glance was not
/// there to see it shrink) is read from its start, not from where the record it was was left: what is new in it,
/// before that place and after it, counted, what was counted not counted again.
#[test]
fn reads_a_record_written_anew_longer_from_its_start() {
    let dir = folder("written-anew");
    let file = dir.join("p").join("s.jsonl");
    let at = |minute: u32| format!("2026-11-18T11:{minute:02}:00Z");
    append(&file, &claude("s1", "msg_1", "req_1", &at(0), "claude-opus-5-5", 1, 1, 1, 1));
    append(&file, &claude("s1", "msg_2", "req_2", &at(1), "claude-opus-5-5", 1, 1, 1, 1));
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 8);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let anew = [
        claude("s1", "msg_3", "req_3", &at(2), "claude-opus-5-5", 10, 10, 10, 10),
        claude("s1", "msg_2", "req_2", &at(1), "claude-opus-5-5", 1, 1, 1, 1),
        claude("s1", "msg_4", "req_4", &at(3), "claude-opus-5-5", 100, 100, 100, 100),
        claude("s1", "msg_5", "req_5", &at(4), "claude-opus-5-5", 1000, 1000, 1000, 1000),
    ];
    std::fs::write(&file, anew.concat()).unwrap();
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 8 + 40 + 400 + 4000);
    let _ = std::fs::remove_dir_all(dir);
}

/// A record written anew that begins as it did and is longer than it was read (its first lines, a kilobyte and more,
/// kept as its tool compacts it, what came after them written otherwise) is read from its start: what is new in it
/// counted, what was counted not counted again, not read on from inside a line where the record it was was left.
#[test]
fn reads_a_record_written_anew_beginning_as_it_did_from_its_start() {
    let dir = folder("written-anew-same-head");
    let file = dir.join("p").join("s.jsonl");
    let at = |minute: u32| format!("2026-11-18T11:{minute:02}:00Z");
    // (A summary longer than the bytes the beginning is told by.)
    let summary = format!("{{\"type\":\"summary\",\"summary\":\"{}\",\"leafUuid\":\"x\"}}
", "a".repeat(2 * HEAD as usize));
    append(&file, &summary);
    append(&file, &claude("s1", "msg_1", "req_1", &at(0), "claude-opus-5-5", 1, 1, 1, 1));
    append(&file, &claude("s1", "msg_2", "req_2", &at(1), "claude-opus-5-5", 1, 1, 1, 1));
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 8);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let anew = [
        summary.clone(),
        claude("s1", "msg_3", "req_3", &at(2), "claude-opus-5-5", 10, 10, 10, 10),
        claude("s1", "msg_2", "req_2", &at(1), "claude-opus-5-5", 1, 1, 1, 1),
        claude("s1", "msg_4", "req_4", &at(3), "claude-opus-5-5", 100, 100, 100, 100),
        claude("s1", "msg_5", "req_5", &at(4), "claude-opus-5-5", 1000, 1000, 1000, 1000),
    ];
    std::fs::write(&file, anew.concat()).unwrap();
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 8 + 40 + 400 + 4000);
    // (Grown as records grow, at its end: read on from where it was left, nothing counted twice.)
    append(&file, &claude("s1", "msg_6", "req_6", &at(5), "claude-opus-5-5", 2, 2, 2, 2));
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 8 + 40 + 400 + 4000 + 8);
    let _ = std::fs::remove_dir_all(dir);
}

/// A line is read whole however it comes, and of one longer than is ever held no more than that is: the bytes it
/// took told all the same (what follows it read from after it), and a line not yet ended not read.
#[test]
fn holds_no_more_of_a_line_than_its_most() {
    let text = format!("short
{}
after
unended", "x".repeat(100));
    let mut lines = std::io::BufReader::with_capacity(7, std::io::Cursor::new(text.into_bytes()));
    let mut line = Vec::new();
    assert_eq!(next_line(&mut lines, &mut line, 16), Some(6));
    assert_eq!(line, b"short
");
    assert_eq!(next_line(&mut lines, &mut line, 16), Some(101));
    assert_eq!(line.len(), 17, "a line longer than the most held to a byte more than it");
    assert_eq!(next_line(&mut lines, &mut line, 16), Some(6));
    assert_eq!(line, b"after
");
    assert_eq!(next_line(&mut lines, &mut line, 16), None);
}

/// ZCode's database busy as it is asked (written to by ZCode, held by its lock): not taken as read, so it is read once
/// it is free, though it is no longer and no newer than it was.
#[test]
fn reads_a_database_again_that_was_busy_as_it_was_asked() {
    let dir = folder("zcode-busy");
    let db = dir.join("cli").join("db");
    std::fs::create_dir_all(&db).unwrap();
    let made = sqlite::Database::made(&db.join("db.sqlite")).expect("Windows' SQLite");
    for sql in [
        "CREATE TABLE session (id TEXT, directory TEXT, path TEXT)".to_string(),
        "CREATE TABLE model_usage (id TEXT, session_id TEXT, turn_id TEXT, model_id TEXT, started_at INTEGER, completed_at INTEGER, duration_ms INTEGER, input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER, computed_total_tokens INTEGER, agent TEXT, mode TEXT)".into(),
        format!("INSERT INTO model_usage VALUES ('r1', 'z1', 't1', 'glm-5.2', {}, NULL, NULL, 10, 5, 0, 0, 0, 15, 'main', NULL)", NOON - 60_000),
    ] {
        made.rows(&sql).expect(&sql);
    }
    let roots = [(Tool::Glm, db.clone())];
    let mut ledger = Ledger::default();
    made.rows("BEGIN EXCLUSIVE").unwrap();
    ledger.refresh(&roots, NOON);
    assert!(spent(&ledger).is_empty(), "nothing read while it is held");
    made.rows("COMMIT").unwrap();
    drop(made);
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger)[0].2.total(), 15);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn names_a_claude_session_by_hand_before_by_summary_before_by_what_was_asked() {
    let dir = folder("claude-titles");
    let file = dir.join("p").join("s.jsonl");
    // (A summary, written before any line names the session: the file's.)
    append(&file, "{\"type\":\"summary\",\"summary\":\"Sensor fixes\",\"leafUuid\":\"x\"}\n");
    append(&file, "{\"type\":\"last-prompt\",\"sessionId\":\"s1\",\"lastPrompt\":\"\\n  fix the fan curve\\nplease\"}\n");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 1, 1, 1));
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("Sensor fixes"));
    append(&file, "{\"type\":\"custom-title\",\"sessionId\":\"s1\",\"customTitle\":\"Fans\"}\n");
    append(&file, "{\"type\":\"last-prompt\",\"sessionId\":\"s1\",\"lastPrompt\":\"and the pump\"}\n");
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("Fans"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A Claude Code session whose last-prompt lines hold no prompt (as many do) is named by what its user last typed,
/// read from the prompts themselves: never by what Claude Code put in as the user's (its meta lines, a summary it
/// carried on from, what the system queued, a command's tags) or by a subagent's task. The title Claude Code gave it
/// itself outranks what was asked and a summary, and one given by hand outranks that.
#[test]
fn names_a_claude_session_by_its_own_title_and_by_what_its_user_typed() {
    let dir = folder("claude-asked");
    let file = dir.join("p").join("s.jsonl");
    let user = |content: &str, rest: &str| format!("{{\"type\":\"user\",\"sessionId\":\"s1\",\"message\":{{\"role\":\"user\",\"content\":\"{content}\"}}{rest}}}\n");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 1, 1, 1));
    append(&file, "{\"type\":\"last-prompt\",\"sessionId\":\"s1\",\"leafUuid\":\"u1\"}\n");
    append(&file, &user("  tune the fans\\nquietly", ",\"promptSource\":\"typed\""));
    append(&file, &user("the earlier part, summed up", ",\"isCompactSummary\":true,\"isVisibleInTranscriptOnly\":true"));
    append(&file, &user("Caveat: the messages below", ",\"isMeta\":true"));
    append(&file, &user("a task queued by the system", ",\"promptSource\":\"system\""));
    append(&file, &user("<command-name>/clear</command-name>", ",\"promptSource\":\"typed\""));
    append(&file, &user("a subagent's task", ",\"isSidechain\":true"));
    append(&file, "{\"type\":\"user\",\"sessionId\":\"s1\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"content\":\"ok\"}]}}\n");
    append(&file, "{\"type\":\"last-prompt\",\"sessionId\":\"s1\",\"leafUuid\":null}\n");
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("tune the fans"));
    // (A prompt from before Claude Code told where prompts came from is the user's.)
    append(&file, &user("and the pump", ""));
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("and the pump"));
    append(&file, "{\"type\":\"ai-title\",\"sessionId\":\"s1\",\"aiTitle\":\"Quieter cooling\"}\n");
    append(&file, &user("and the case fans", ",\"promptSource\":\"queued\""));
    append(&file, "{\"type\":\"summary\",\"sessionId\":\"s1\",\"summary\":\"Sensor fixes\"}\n");
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("Quieter cooling"));
    append(&file, "{\"type\":\"custom-title\",\"sessionId\":\"s1\",\"customTitle\":\"Fans\"}\n");
    append(&file, "{\"type\":\"ai-title\",\"sessionId\":\"s1\",\"aiTitle\":\"Fan curves\"}\n");
    ledger.refresh(&roots, NOON);
    assert_eq!(ledger.sessions_since(0)[0].title.as_deref(), Some("Fans"));
    let _ = std::fs::remove_dir_all(dir);
}

/// What was kept from a reading that read less of each record than this one does is let go of, to be read afresh:
/// the files it read are not read on from where it left off, which would never see what it did not read.
#[test]
fn what_was_kept_from_an_older_reading_is_read_afresh() {
    let dir = folder("kept-older");
    let records = dir.join("records");
    let file = records.join("p").join("s.jsonl");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 2, 3, 4));
    append(&file, "{\"type\":\"ai-title\",\"sessionId\":\"s1\",\"aiTitle\":\"Quieter cooling\"}\n");
    let roots = [(Tool::Claude, records.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    ledger.save(&dir).unwrap();
    let kept = std::fs::read(dir.join(FILE)).unwrap();
    let line = kept.iter().position(|&byte| byte == b'\n').unwrap();
    let mut first: serde_json::Value = serde_json::from_slice(&kept[..line]).unwrap();
    assert!(!Ledger::load(&dir).unwrap().refresh(&roots, NOON), "kept by this reading: read on from where it was");
    first.as_object_mut().unwrap().remove("read_as");
    let mut older = serde_json::to_vec(&first).unwrap();
    older.extend_from_slice(&kept[line..]);
    std::fs::write(dir.join(FILE), older).unwrap();
    let mut again = Ledger::load(&dir).unwrap();
    assert!(again.sessions_since(0).is_empty(), "an older reading's let go of");
    again.refresh(&roots, NOON);
    assert_eq!(again.sessions_since(0)[0].title.as_deref(), Some("Quieter cooling"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Codex's lines: a session's start, a turn's model, and what a response spent with the limits as they stood.
fn codex_meta(session: &str) -> String {
    format!(r#"{{"timestamp":"2026-11-18T10:00:00.000Z","type":"session_meta","payload":{{"id":"{session}","cwd":"D:\\code","cli_version":"0.99.0"}}}}"#) + "\n"
}

fn codex_turn(model: &str) -> String {
    format!(r#"{{"timestamp":"2026-11-18T10:00:01.000Z","type":"turn_context","payload":{{"model":"{model}","cwd":"D:\\code","effort":"high"}}}}"#) + "\n"
}

fn codex_count(time: &str, total: u64, input: u64, cached: u64, output: u64, reasoning: u64, used: f32, resets: u64) -> String {
    format!(
        r#"{{"timestamp":"{time}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":0,"cached_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":{total}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":{reasoning},"total_tokens":{}}},"model_context_window":258400}},"rate_limits":{{"limit_id":"codex","limit_name":null,"primary":{{"used_percent":{used},"window_minutes":300,"resets_at":{resets}}},"secondary":{{"used_percent":40.0,"window_minutes":10080,"resets_at":1796000000}},"plan_type":"plus","credits":null}}}}}}"#,
        input + output
    ) + "\n"
}

#[test]
fn counts_codex_responses_by_their_last_usage_once_with_the_latest_limits() {
    let dir = folder("codex");
    let file = dir.join("sessions").join("2026").join("11").join("18").join("rollout-a.jsonl");
    append(&file, &codex_meta("t1"));
    append(&file, &codex_turn("gpt-5.5-codex"));
    append(&file, &codex_count("2026-11-18T10:01:00.000Z", 1100, 1000, 800, 100, 30, 12.5, 1795530000));
    // (Told again unchanged: spent nothing new.)
    append(&file, &codex_count("2026-11-18T10:01:02.000Z", 1100, 1000, 800, 100, 30, 12.5, 1795530000));
    append(&file, &codex_count("2026-11-18T10:30:00.000Z", 1650, 500, 500, 50, 0, 20.0, 1795530000));
    // (A session forked from it starts with a copy of what it spent.)
    let fork = dir.join("sessions").join("2026").join("11").join("18").join("rollout-b.jsonl");
    append(&fork, &codex_meta("t2"));
    append(&fork, &codex_turn("gpt-5.5-codex"));
    append(&fork, &codex_count("2026-11-18T10:01:00.000Z", 1100, 1000, 800, 100, 30, 12.5, 1795530000));
    append(&fork, &codex_count("2026-11-18T11:00:00.000Z", 1300, 200, 0, 0, 0, 25.0, 1795530000));
    // (The names of the sessions, renamed later.)
    let index = dir.join("session_index.jsonl");
    append(&index, "{\"id\":\"t1\",\"thread_name\":\"Port the sensors\",\"updated_at\":\"2026-11-18T10:00:00Z\"}\n");
    append(&index, "{\"id\":\"t1\",\"thread_name\":\"Port the sensors to macOS\",\"updated_at\":\"2026-11-18T10:40:00Z\"}\n");
    let mut ledger = Ledger::default();
    ledger.refresh(&[(Tool::Codex, dir.join("sessions")), (Tool::Codex, index)], NOON);
    assert_eq!(spent(&ledger), vec![(Tool::Codex, "gpt-5.5-codex".to_string(), Tokens { input: 200 + 0 + 200, output: 150, cache_read: 1300, cache_write: 0, reasoning: 30 })]);
    let sessions = ledger.sessions_since(0);
    assert_eq!(sessions.iter().map(|session| (session.id.as_str(), session.title.as_deref(), session.spent_between(0, NOON))).collect::<Vec<_>>(), [("t2", None, 200), ("t1", Some("Port the sensors to macOS"), 1650)]);
    assert_eq!(
        ledger.limits(),
        [Limit {
            tool: Tool::Codex,
            id: "codex".to_string(),
            name: None,
            plan: Some("plus".to_string()),
            windows: vec![Window { minutes: 300, used: 25.0, resets: Some(1_795_530_000_000) }, Window { minutes: 10080, used: 40.0, resets: Some(1_796_000_000_000) }],
            balance: None,
            told: moment("2026-11-18T11:00:00Z").unwrap(),
        }]
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Codex's limits are the ChatGPT account's, used elsewhere too (as a user's, shared with another, were used on another
/// PC while their logs here last told of them the day before): those its account tells as it is asked stand over
/// those its logs told before, and those its logs tell later over them. Asking it and failing changes nothing.
#[test]
fn codexs_limits_asked_of_its_account_stand_over_its_older_logs() {
    let dir = folder("codex-account");
    let file = dir.join("sessions").join("2026").join("11").join("18").join("rollout-a.jsonl");
    append(&file, &codex_meta("t1"));
    append(&file, &codex_turn("gpt-5.5-codex"));
    append(&file, &codex_count("2026-11-18T10:01:00.000Z", 1100, 1000, 800, 100, 30, 12.5, 1795530000));
    let mut ledger = Ledger::default();
    ledger.refresh(&[(Tool::Codex, dir.join("sessions"))], NOON);
    let asked = |used: f32, told: u64| Limit { tool: Tool::Codex, id: "codex".into(), name: None, plan: Some("plus".into()), windows: vec![Window { minutes: 300, used, resets: None }], balance: None, told };
    let shown = |ledger: &Ledger| ledger.limits().iter().find(|limit| limit.tool == Tool::Codex && limit.id == "codex").map(|limit| limit.windows[0].used);
    assert_eq!(shown(&ledger), Some(12.5));
    assert!(ledger.read_of(Tool::Codex, 1, Ok(asked(13.0, NOON)), NOON));
    assert_eq!(shown(&ledger), Some(13.0));
    // (Failing, as with its sign-in expired: what was told stands.)
    ledger.read_of(Tool::Codex, 1, Err(Failed::Key), NOON);
    assert_eq!(shown(&ledger), Some(13.0));
    // Its logs telling of a later response: theirs.
    append(&file, &codex_count("2026-11-18T12:30:00.000Z", 1300, 200, 0, 0, 0, 30.0, 1795530000));
    ledger.refresh(&[(Tool::Codex, dir.join("sessions"))], NOON + 3_600_000);
    assert_eq!(shown(&ledger), Some(30.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn keeps_what_was_read_from_one_run_to_the_next() {
    let dir = folder("kept");
    let records = dir.join("records");
    let file = records.join("p").join("s.jsonl");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 2, 3, 4));
    append(&file, "{\"type\":\"custom-title\",\"sessionId\":\"s1\",\"customTitle\":\"Fans\"}\n");
    let roots = [(Tool::Claude, records.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    ledger.limits.push(Limit { tool: Tool::Codex, id: "codex".to_string(), name: None, plan: None, windows: vec![Window { minutes: 300, used: 1.5, resets: None }], balance: None, told: NOON });
    ledger.save(&dir).unwrap();
    let mut again = Ledger::load(&dir).unwrap();
    assert_eq!(spent(&again), spent(&ledger));
    assert_eq!(again.sessions_since(0), ledger.sessions_since(0));
    assert_eq!(again.limits(), ledger.limits());
    assert!(!again.refresh(&roots, NOON), "nothing read again");
    // (The same response in another file, read after: counted already.)
    append(&records.join("p").join("t.jsonl"), &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 2, 3, 4));
    again.refresh(&roots, NOON);
    assert_eq!(spent(&again)[0].2.total(), 10);
    // (A name given by hand is not taken over by what was asked later.)
    append(&file, "{\"type\":\"last-prompt\",\"sessionId\":\"s1\",\"lastPrompt\":\"later\"}\n");
    again.refresh(&roots, NOON);
    assert_eq!(again.sessions_since(0)[0].title.as_deref(), Some("Fans"));
    // (Kept unreadably: read afresh.)
    std::fs::write(dir.join(FILE), b"{not json\n").unwrap();
    assert!(spent(&Ledger::load(&dir).unwrap()).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// What was kept that is there and cannot be read (a folder in its place stands for one held by another program) is not
/// taken for none and written over: the days the records no longer tell are there once it can be.
#[test]
fn what_was_kept_and_cannot_be_read_is_not_lost() {
    let dir = folder("unread");
    let records = dir.join("records");
    let file = records.join("p").join("s.jsonl");
    let many: String = (0..2000).map(|n| claude("s1", &format!("msg_{n}"), &format!("req_{n}"), "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 2, 3, 4)).collect();
    append(&file, &many);
    let roots = [(Tool::Claude, records.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    ledger.save(&dir).unwrap();
    append(&file, &claude("s1", "msg_x", "req_x", "2026-11-18T11:30:00Z", "claude-opus-5-5", 5, 0, 0, 0));
    ledger.refresh(&roots, NOON);
    ledger.save(&dir).unwrap();
    assert!(dir.join(PARTS).exists());
    let _ = std::fs::remove_dir_all(&records);
    for name in [PARTS, FILE] {
        let (path, aside) = (dir.join(name), dir.join("aside"));
        std::fs::rename(&path, &aside).unwrap();
        std::fs::create_dir(&path).unwrap();
        let unread = Ledger::load(&dir);
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&aside, &path).unwrap();
        // (What was taken for all there is, kept as something new is told.)
        if let Ok(mut taken) = unread {
            taken.limits.push(Limit { tool: Tool::Codex, id: "codex".to_string(), name: None, plan: None, windows: Vec::new(), balance: None, told: NOON });
            taken.save(&dir).unwrap();
        }
        assert_eq!(spent(&Ledger::load(&dir).unwrap()), spent(&ledger), "{name} not read");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// What changed since the ledger was kept whole is kept a part at a time after it, and read with it in turn: what
/// was read since, what was let go of, the limits as they are. A part cut short is not read (nor what it changed), and
/// the next is written in its place. Once the parts are half as long as the whole, the whole is kept anew.
#[test]
fn keeps_what_changed_a_part_at_a_time() {
    let dir = folder("parts");
    let records = dir.join("records");
    let file = records.join("p").join("s.jsonl");
    let many: String = (0..2000).map(|n| claude("s1", &format!("msg_{n}"), &format!("req_{n}"), "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 2, 3, 4)).collect();
    append(&file, &many);
    let roots = [(Tool::Claude, records.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    ledger.save(&dir).unwrap();
    assert!(!dir.join(PARTS).exists(), "kept whole the first time");
    let whole = std::fs::read(dir.join(FILE)).unwrap();
    let same = |one: &Ledger, other: &Ledger| {
        assert_eq!(spent(one), spent(other));
        assert_eq!(one.sessions_since(0), other.sessions_since(0));
        assert_eq!(one.limits(), other.limits());
        assert_eq!((&one.files, &one.counted, one.titled.len()), (&other.files, &other.counted, other.titled.len()));
    };

    // Read on: a part after the whole (a session last answered before the days kept, its file last written to as they
    // begin).
    append(&records.join("p").join("t.jsonl"), &claude("s2", "msg_x", "req_x", "2026-10-01T11:30:00Z", "claude-opus-5-5", 5, 0, 0, 0));
    std::fs::File::options().write(true).open(records.join("p").join("t.jsonl")).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(NOON - 31 * DAY_MS)).unwrap();
    append(&file, "{\"type\":\"custom-title\",\"sessionId\":\"s1\",\"customTitle\":\"Fans\"}\n");
    ledger.refresh(&roots, NOON);
    ledger.limits.push(Limit { tool: Tool::Codex, id: "codex".to_string(), name: None, plan: None, windows: vec![Window { minutes: 300, used: 1.5, resets: None }], balance: None, told: NOON });
    ledger.save(&dir).unwrap();
    assert!(std::fs::read(dir.join(FILE)).unwrap() == whole, "the whole as it was");
    let one_part = std::fs::metadata(dir.join(PARTS)).unwrap().len();
    let s2 = (Tool::Claude, "s2".to_string());
    assert!(ledger.sessions.contains_key(&s2));
    let mut again = Ledger::load(&dir).unwrap();
    same(&again, &ledger);
    assert!(!again.refresh(&roots, NOON), "nothing read again");

    // Another part, two days on: one session let go of (its file not written to within the days kept), the other read on.
    append(&file, &claude("s1", "msg_y", "req_y", "2026-11-18T11:45:00Z", "claude-opus-5-5", 7, 0, 0, 0));
    std::fs::File::options().write(true).open(records.join("p").join("t.jsonl")).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(NOON - 40 * DAY_MS)).unwrap();
    ledger.refresh(&roots, NOON + 2 * DAY_MS);
    assert!(!ledger.sessions.contains_key(&s2), "let go of");
    let before = Ledger::load(&dir).unwrap();
    ledger.save(&dir).unwrap();
    assert!(std::fs::metadata(dir.join(PARTS)).unwrap().len() > one_part);
    same(&Ledger::load(&dir).unwrap(), &ledger);
    assert!(!Ledger::load(&dir).unwrap().sessions.contains_key(&s2));

    // The last part cut short: read as far as the one before, the next written in its place.
    let parts = std::fs::read(dir.join(PARTS)).unwrap();
    std::fs::write(dir.join(PARTS), &parts[..parts.len() - 1]).unwrap();
    let mut cut = Ledger::load(&dir).unwrap();
    same(&cut, &before);
    append(&file, &claude("s1", "msg_z", "req_z", "2026-11-18T11:50:00Z", "claude-opus-5-5", 9, 0, 0, 0));
    cut.refresh(&roots, NOON);
    cut.save(&dir).unwrap();
    same(&Ledger::load(&dir).unwrap(), &cut);

    // Cut short by another meanwhile: nothing written after what is left, kept whole instead.
    std::fs::write(dir.join(PARTS), &std::fs::read(dir.join(PARTS)).unwrap()[..PARTS_BEGINNING as usize]).unwrap();
    append(&file, &claude("s1", "msg_w", "req_w", "2026-11-18T11:52:00Z", "claude-opus-5-5", 3, 0, 0, 0));
    cut.refresh(&roots, NOON);
    cut.save(&dir).unwrap();
    assert!(!dir.join(PARTS).exists());
    same(&Ledger::load(&dir).unwrap(), &cut);

    // Kept whole again as it was: the parts kept after the one before (were they not let go of) are not taken after it.
    let whole_before = std::fs::read(dir.join(FILE)).unwrap();
    cut.limits.push(Limit { tool: Tool::Kimi, id: "kimi".to_string(), name: None, plan: None, windows: vec![Window { minutes: 300, used: 2.0, resets: None }], balance: None, told: NOON });
    cut.save(&dir).unwrap();
    let stale = std::fs::read(dir.join(PARTS)).unwrap();
    cut.limits.pop();
    cut.kept = None;
    cut.save(&dir).unwrap();
    std::fs::write(dir.join(PARTS), &stale).unwrap();
    assert!(std::fs::read(dir.join(FILE)).unwrap() != whole_before);
    same(&Ledger::load(&dir).unwrap(), &cut);

    // The parts grown past half the whole: kept whole anew, the parts let go of.
    let mut whole_again = Ledger::load(&dir).unwrap();
    let more: String = (0..2000).map(|n| claude("s1", &format!("more_{n}"), &format!("rq_{n}"), "2026-11-18T11:55:00Z", "claude-opus-5-5", 1, 0, 0, 0)).collect();
    append(&file, &more);
    whole_again.refresh(&roots, NOON);
    whole_again.save(&dir).unwrap();
    assert!(!dir.join(PARTS).exists());
    same(&Ledger::load(&dir).unwrap(), &whole_again);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lets_go_of_what_was_spent_before_the_days_kept() {
    let dir = folder("forget");
    let file = dir.join("p").join("s.jsonl");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-10-01T11:00:00Z", "claude-opus-5-5", 1, 0, 0, 0));
    append(&file, &claude("s2", "msg_2", "req_2", "2026-11-17T11:00:00Z", "claude-opus-5-5", 2, 0, 0, 0));
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(NOON)).unwrap();
    let roots = [(Tool::Claude, dir.clone())];
    let mut ledger = Ledger::default();
    ledger.refresh(&roots, NOON);
    assert_eq!(spent(&ledger)[0].2.total(), 2, "spent before the days kept is not counted");
    assert_eq!(ledger.sessions_since(0).len(), 1);
    // (A month on, with the file not written to since: let go of whole.)
    assert!(ledger.refresh(&roots, NOON + 40 * DAY_MS));
    assert!(spent(&ledger).is_empty());
    assert!(ledger.sessions_since(0).is_empty());
    assert!(ledger.files.is_empty() && ledger.counted.is_empty());
    ledger.limits.push(Limit { tool: Tool::Codex, id: "codex".to_string(), name: None, plan: None, windows: vec![Window { minutes: 300, used: 1.5, resets: None }], balance: None, told: NOON });
    assert!(ledger.refresh(&roots, NOON + 40 * DAY_MS));
    assert!(ledger.limits().is_empty(), "a limit told before the days kept is let go of");
    let codex = dir.join("codex").join("rollout.jsonl");
    append(&codex, &codex_meta("t1"));
    append(&codex, &codex_turn("gpt-5.5-codex"));
    append(&codex, &codex_count("2026-11-18T10:01:00.000Z", 1100, 1000, 800, 100, 30, 12.5, 1795530000));
    // (Written to within the days kept, as a session's log is that went on: read.)
    std::fs::File::options().write(true).open(&codex).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(NOON + 40 * DAY_MS)).unwrap();
    ledger.refresh(&[(Tool::Codex, dir.join("codex"))], NOON + 40 * DAY_MS);
    assert_eq!(ledger.files.len(), 1);
    assert!(ledger.limits().is_empty(), "nor taken in as it is read");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tells_what_was_spent_by_quarter_hour() {
    let dir = folder("quarters");
    let file = dir.join("p").join("s.jsonl");
    append(&file, &claude("s1", "msg_1", "req_1", "2026-11-18T11:00:00Z", "claude-opus-5-5", 1, 0, 0, 0));
    append(&file, &claude("s1", "msg_2", "req_2", "2026-11-18T11:14:59Z", "claude-opus-5-5", 2, 0, 0, 0));
    append(&file, &claude("s1", "msg_3", "req_3", "2026-11-18T11:45:00Z", "claude-opus-5-5", 4, 0, 0, 0));
    let mut ledger = Ledger::default();
    ledger.refresh(&[(Tool::Claude, dir.clone())], NOON);
    let eleven = moment("2026-11-18T11:00:00Z").unwrap();
    assert_eq!(ledger.by_quarter(None, eleven, NOON), [3, 0, 0, 4]);
    assert_eq!(ledger.by_quarter(Some(Tool::Codex), eleven, NOON), [0, 0, 0, 0]);
    assert_eq!(ledger.spent_between(eleven + QUARTER_MS, NOON)[0].2.total(), 4);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reads_the_times_records_are_written_in() {
    assert_eq!(moment("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(moment("2026-11-18T12:00:00.000Z"), Some(NOON));
    assert_eq!(moment("2026-11-18T12:00:00.1234567Z"), Some(NOON + 123));
    assert_eq!(moment("2026-11-18T20:00:00+08:00"), Some(NOON));
    assert_eq!(moment("2026-11-18T07:30:00.5-04:30"), Some(NOON + 500));
    assert_eq!(moment("2026-11-18"), None);
    assert_eq!(moment("2026-11-18T12:00:00 UTC"), None);
    for ms in [0, NOON + 1, NOON + 59 * 60_000 + 999, 951_782_400_000] {
        assert_eq!(moment(&stamp(ms)), Some(ms));
    }
    assert_eq!(moment("2024-03-01T00:00:00Z").unwrap() - moment("2024-02-28T00:00:00Z").unwrap(), 2 * DAY_MS);
}

#[test]
fn begins_the_day_at_this_pcs_midnight() {
    let start = today_start(NOON);
    assert!(start <= NOON && NOON - start < DAY_MS);
    assert_eq!(today_start(start), start);
    assert_eq!(today_start(start + DAY_MS - 1), start);
    // (Summer time begins or ends on some days: the next day begins within an hour of a day after.)
    let next = today_start(start + DAY_MS + 2 * 60 * 60 * 1000);
    assert!(next.abs_diff(start + DAY_MS) <= 60 * 60 * 1000);
}

/// This PC's own records read (into a folder of the test's own), as Glance would as it starts and again a minute on:
/// how long each took, and what was spent today and this week by tool and model, with the limits, for comparing with
/// what the tools show. Nothing a session says (its title, its folder) is shown.
#[test]
#[ignore = "reads this PC's records: run by hand"]
fn reads_this_pcs_records() {
    let dir = folder("this-pc");
    let roots = roots();
    let now = crate::station::now_ms();
    let mut ledger = Ledger::default();
    let first = std::time::Instant::now();
    ledger.refresh(&roots, now);
    let first = first.elapsed();
    ledger.save(&dir).unwrap();
    let kept = std::fs::metadata(dir.join(FILE)).unwrap().len();
    let again = std::time::Instant::now();
    let mut loaded = Ledger::load(&dir).unwrap();
    loaded.refresh(&roots, crate::station::now_ms());
    let again = again.elapsed();
    let usage = ledger.usage(now);
    println!("usage: {} today by model, days {:?}, {} quarters today, {} sessions", usage.spent_today.len(), usage.days, usage.quarters.first().map_or(0, |(_, quarters)| quarters.len()), usage.sessions.len());
    println!("read whole {first:?}, kept {kept} bytes, loaded and read again {again:?}, {} files", ledger.files.len());
    let today = today_start(now);
    for (name, from) in [("today", today), ("week", today - 6 * DAY_MS)] {
        for (tool, model, tokens) in ledger.spent_between(from, now) {
            println!("{name} {tool:?} {model}: {tokens:?} total {}", tokens.total());
        }
        let sessions = ledger.sessions_since(from);
        for tool in [Tool::Claude, Tool::Codex] {
            let of: Vec<_> = sessions.iter().filter(|session| session.tool == tool).collect();
            println!("{name} {tool:?} sessions {}, titled {}, with a folder {}", of.len(), of.iter().filter(|session| session.title.is_some()).count(), of.iter().filter(|session| session.folder.is_some()).count());
        }
    }
    for limit in ledger.limits() {
        println!("limit {} plan {:?} windows {:?} told {} min ago", limit.id, limit.plan, limit.windows.iter().map(|window| (window.minutes, window.used)).collect::<Vec<_>>(), (now - limit.told) / 60_000);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// What a provider's account spent today, counted from one reading to the next where it does not tell it: what its
/// balance fell by (a rise is money paid in, counted on from), from the day's first reading (what fell since a reading
/// of a day before not counted, nor what another key's account was read as); what it tells of today kept as it is; a
/// reading failed keeping what was read, told as failed; its key taken away, all of it let go of.
#[test]
fn counts_what_an_account_spent_today_from_its_balance() {
    const HOUR: u64 = 3_600_000;
    let read = |amount: f64, today: Option<f64>, at: u64| -> Result<Limit, Failed> {
        let balance = Balance { currency: "CNY".into(), amount: Some(amount), today, since: None, spent: None };
        Ok(Limit { tool: Tool::DeepSeek, id: "deepseek".into(), name: None, plan: None, windows: Vec::new(), balance: Some(balance), told: at })
    };
    let shown = |ledger: &Ledger| ledger.limits[0].balance.as_ref().map(|balance| (balance.today, balance.since)).unwrap();
    let mut ledger = Ledger::default();
    assert!(ledger.read_of(Tool::DeepSeek, 1, read(100.0, None, NOON), NOON));
    assert_eq!(shown(&ledger), (Some(0.0), Some(NOON)));
    ledger.read_of(Tool::DeepSeek, 1, read(97.5, None, NOON + HOUR), NOON + HOUR);
    ledger.read_of(Tool::DeepSeek, 1, read(147.5, None, NOON + 2 * HOUR), NOON + 2 * HOUR);
    ledger.read_of(Tool::DeepSeek, 1, read(146.0, None, NOON + 3 * HOUR), NOON + 3 * HOUR);
    assert_eq!(shown(&ledger), (Some(4.0), Some(NOON)));
    // Failed: what was read kept, and told as failed till it is read again.
    assert!(ledger.read_of(Tool::DeepSeek, 1, Err(Failed::Key), NOON + 4 * HOUR));
    assert!(!ledger.read_of(Tool::DeepSeek, 1, Err(Failed::Key), NOON + 4 * HOUR));
    assert_eq!((shown(&ledger), ledger.usage(NOON + 4 * HOUR).failed), ((Some(4.0), Some(NOON)), vec![(Tool::DeepSeek, Failed::Key)]));
    // Days later, counted from that reading: what fell since days before is not today's alone.
    ledger.read_of(Tool::DeepSeek, 1, read(145.0, None, NOON + 4 * DAY_MS), NOON + 4 * DAY_MS);
    assert_eq!((shown(&ledger), ledger.usage(NOON + 4 * DAY_MS).failed), ((Some(0.0), Some(NOON + 4 * DAY_MS)), vec![]));
    ledger.read_of(Tool::DeepSeek, 1, read(144.0, None, NOON + 4 * DAY_MS + HOUR), NOON + 4 * DAY_MS + HOUR);
    assert_eq!(shown(&ledger), (Some(1.0), Some(NOON + 4 * DAY_MS)));
    // Read by another key: another account, counted from its own first reading, not from the balance of the first.
    ledger.read_of(Tool::DeepSeek, 2, read(10.0, None, NOON + 4 * DAY_MS + 2 * HOUR), NOON + 4 * DAY_MS + 2 * HOUR);
    assert_eq!(shown(&ledger), (Some(0.0), Some(NOON + 4 * DAY_MS + 2 * HOUR)));
    ledger.read_of(Tool::DeepSeek, 2, read(8.0, None, NOON + 4 * DAY_MS + 3 * HOUR), NOON + 4 * DAY_MS + 3 * HOUR);
    assert_eq!(shown(&ledger), (Some(2.0), Some(NOON + 4 * DAY_MS + 2 * HOUR)));
    // Kept from one run to the next.
    let again = Ledger::from_bytes(&ledger.to_bytes()).unwrap();
    assert_eq!(again.paid, ledger.paid);
    // Told by the provider: as it is told.
    ledger.read_of(Tool::DeepSeek, 2, read(140.0, Some(7.25), NOON + 4 * DAY_MS + 4 * HOUR), NOON + 4 * DAY_MS + 4 * HOUR);
    assert_eq!(shown(&ledger), (Some(7.25), None));
    // Its key taken away: what was read forgotten, and told as unkeyed (once) till it is read again.
    assert!(ledger.unkeyed(Tool::DeepSeek) && ledger.limits.is_empty() && ledger.paid.is_empty());
    assert!(!ledger.unkeyed(Tool::DeepSeek));
    assert_eq!(ledger.usage(NOON + DAY_MS).unkeyed, vec![Tool::DeepSeek]);
    assert!(ledger.read_of(Tool::DeepSeek, 1, Err(Failed::Unavailable), NOON + DAY_MS + 2 * HOUR));
    assert!(ledger.usage(NOON + DAY_MS).unkeyed.is_empty());
}

/// A line of Kimi Code's: what agent `agent` of a session spent at `at` (ms), as its record writes it.
fn kimi(agent: &str, at: u64, scope: &str, input: u64, output: u64, read: u64, write: u64) -> String {
    format!(r#"{{"type":"usage.record","agentId":"{agent}","model":"kimi-for-coding","usage":{{"inputOther":{input},"output":{output},"inputCacheRead":{read},"inputCacheCreation":{write}}},"usageScope":"{scope}","time":{at}}}"#) + "\n"
}

/// Kimi Code's sessions: each request's spending counted once (its main agent's and its subagents', each in a record of
/// its own), the session known by its folder, its folder by its agent's binding, its title by what the user asked
/// last (not by a subagent's task).
#[test]
fn reads_kimi_codes_sessions_by_their_agents_records() {
    let dir = folder("kimi");
    let session = dir.join("sessions").join("wd_glance_1a2b").join("session_k1");
    let main = session.join("agents").join("main").join("wire.jsonl");
    append(&main, "{\"type\":\"metadata\",\"protocol_version\":\"2\",\"created_at\":1}\n");
    append(&main, "{\"type\":\"profile.bind\",\"agentId\":\"main\",\"environmentDisclosure\":{\"cwd\":\"E:\\\\work\"},\"time\":1}\n");
    append(&main, "{\"type\":\"turn.prompt\",\"agentId\":\"main\",\"input\":[{\"type\":\"text\",\"text\":\"tidy the sensors\"}],\"origin\":{\"kind\":\"user\"},\"time\":2}\n");
    append(&main, &kimi("main", NOON - 3_600_000, "turn", 100, 20, 3_000, 400));
    append(&main, &kimi("main", NOON - 3_000_000, "session", 5, 1, 0, 0));
    let sub = session.join("agents").join("agent-0").join("wire.jsonl");
    append(&sub, "{\"type\":\"turn.prompt\",\"agentId\":\"agent-0\",\"input\":[{\"type\":\"text\",\"text\":\"read the fan module\"}],\"origin\":{\"kind\":\"system_trigger\"},\"time\":3}\n");
    append(&sub, &kimi("agent-0", NOON - 3_500_000, "turn", 10, 2, 300, 0));
    let roots = [(Tool::Kimi, dir.join("sessions"))];
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&roots, NOON));
    assert_eq!(spent(&ledger), vec![(Tool::Kimi, "kimi-for-coding".to_string(), Tokens { input: 115, output: 23, cache_read: 3_300, cache_write: 400, reasoning: 0 })]);
    let sessions = ledger.sessions_since(0);
    assert_eq!(
        sessions.iter().map(|session| (session.tool, session.id.as_str(), session.folder.as_deref(), session.title.as_deref())).collect::<Vec<_>>(),
        [(Tool::Kimi, "k1", Some("E:\\work"), Some("tidy the sensors"))]
    );
    // (The same request read again, from a copy of the record: not counted again.)
    append(&session.join("agents").join("main").join("copy.jsonl"), &kimi("main", NOON - 3_600_000, "turn", 100, 20, 3_000, 400));
    ledger.refresh(&roots, NOON);
    assert_eq!(spent(&ledger)[0].2.total(), 115 + 23 + 3_300 + 400);
    assert_eq!(kimi::session_of(&main).as_deref(), Some("k1"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A line of Qwen Code's: its answer `uuid` in `session` at `time`, as it spent (its thoughts' count, and the total it
/// tells, where it tells one).
fn qwen(uuid: &str, time: &str, prompt: u64, answer: u64, thoughts: u64, cached: u64, total: Option<u64>) -> String {
    let total = total.map_or(String::new(), |total| format!(r#","totalTokenCount":{total}"#));
    format!(
        r#"{{"uuid":"{uuid}","parentUuid":null,"sessionId":"q1","timestamp":"{time}","type":"assistant","cwd":"D:\\app","model":"qwen3-coder-plus","usageMetadata":{{"promptTokenCount":{prompt},"candidatesTokenCount":{answer},"thoughtsTokenCount":{thoughts},"cachedContentTokenCount":{cached}{total}}}}}"#
    ) + "\n"
}

/// Qwen Code's sessions: each answer counted once by its id, its prompt less what came from the cache, its thoughts
/// among its answer where the total it tells is the prompt's and the answer's alone (else beside it); the session's
/// folder, and its title from what the user asked.
#[test]
fn reads_qwen_codes_answers_with_their_thoughts() {
    let dir = folder("qwen");
    let file = dir.join("projects").join("D--app").join("chats").join("q1.jsonl");
    append(&file, "{\"uuid\":\"u0\",\"sessionId\":\"q1\",\"timestamp\":\"2026-11-18T10:00:00.000Z\",\"type\":\"user\",\"cwd\":\"D:\\\\app\",\"message\":{\"role\":\"user\",\"parts\":[{\"text\":\"add the lunar date\"}]}}\n");
    // (Thoughts among the answer: the total is the prompt's and the answer's.)
    append(&file, &qwen("a1", "2026-11-18T10:01:00.000Z", 1_000, 300, 100, 400, Some(1_300)));
    // (Thoughts beside it.)
    append(&file, &qwen("a2", "2026-11-18T10:02:00.000Z", 500, 50, 20, 0, Some(570)));
    append(&file, &qwen("a2", "2026-11-18T10:02:00.000Z", 500, 50, 20, 0, Some(570)));
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&[(Tool::Qwen, dir.join("projects"))], NOON));
    assert_eq!(spent(&ledger), vec![(Tool::Qwen, "qwen3-coder-plus".to_string(), Tokens { input: 600 + 500, output: 300 + 70, cache_read: 400, cache_write: 0, reasoning: 120 })]);
    let sessions = ledger.sessions_since(0);
    assert_eq!(
        sessions.iter().map(|session| (session.id.as_str(), session.folder.as_deref(), session.title.as_deref())).collect::<Vec<_>>(),
        [("q1", Some("D:\\app"), Some("add the lunar date"))]
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// ZCode's database: each row counted once, however often it is asked again as the database is written to; where a
/// row tells its total, its input and output read as that total counts them (the cache's and the reasoning among
/// them, or beside them); a row of the later kind telling none as it is; a database of the first kind (no total
/// column) with them always among; the session's folder from its table.
#[test]
fn reads_zcodes_database_as_its_totals_count() {
    let dir = folder("zcode");
    let db = dir.join("cli").join("db");
    std::fs::create_dir_all(&db).unwrap();
    let later = sqlite::Database::made(&db.join("db.sqlite")).expect("Windows' SQLite");
    let hour = 3_600_000;
    for sql in [
        "CREATE TABLE session (id TEXT, directory TEXT, path TEXT)".to_string(),
        "CREATE TABLE model_usage (id TEXT, session_id TEXT, turn_id TEXT, model_id TEXT, started_at INTEGER, completed_at INTEGER, duration_ms INTEGER, input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER, computed_total_tokens INTEGER, agent TEXT, mode TEXT)".into(),
        "INSERT INTO session VALUES ('z1', 'E:\\work', '')".into(),
        // (Among: its total is its input's and output's.)
        format!("INSERT INTO model_usage VALUES ('r1', 'z1', 't1', 'GLM-5.2', {}, NULL, NULL, 1000, 300, 100, 600, 200, 1300, 'main', NULL)", NOON - 2 * hour),
        // (Beside: its total is every count's.)
        format!("INSERT INTO model_usage VALUES ('r2', 'z1', 't1', 'glm-5.2', NULL, {}, 60000, 100, 30, 10, 50, 0, 190, 'main', NULL)", NOON - hour),
        // (No total: as it is.)
        format!("INSERT INTO model_usage VALUES ('r3', 'z1', 't2', 'glm-5.2', {}, NULL, NULL, 10, 5, 2, 3, 0, NULL, 'main', NULL)", NOON - hour),
    ] {
        later.rows(&sql).expect(&sql);
    }
    drop(later);
    let roots = [(Tool::Glm, db.clone())];
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&roots, NOON));
    let among = Tokens { input: 200, output: 300, cache_read: 600, cache_write: 200, reasoning: 100 };
    let beside = Tokens { input: 100, output: 40, cache_read: 50, cache_write: 0, reasoning: 10 };
    let plain = Tokens { input: 10, output: 7, cache_read: 3, cache_write: 0, reasoning: 2 };
    let mut all = among;
    all.add(beside);
    all.add(plain);
    assert_eq!(spent(&ledger), vec![(Tool::Glm, "glm-5.2".to_string(), all)]);
    let sessions = ledger.sessions_since(0);
    assert_eq!(sessions.iter().map(|session| (session.id.as_str(), session.folder.as_deref(), session.last)).collect::<Vec<_>>(), [("z1", Some("E:\\work"), NOON - hour)]);
    // (Written to again: asked again, what was counted not counted again.)
    let later = sqlite::Database::made(&db.join("db.sqlite")).unwrap();
    later.rows(&format!("INSERT INTO model_usage VALUES ('r4', 'z1', 't3', 'glm-5.2', {}, NULL, NULL, 1, 1, 0, 0, 0, 2, 'main', NULL)", NOON - 60_000)).unwrap();
    drop(later);
    std::thread::sleep(std::time::Duration::from_millis(20));
    // (Told by the name of what is written ahead of it, gone by now.)
    ledger.read_paths(Tool::Glm, &[db.join("db.sqlite-wal")], NOON);
    assert_eq!(spent(&ledger)[0].2.total(), all.total() + 2);
    // A database of the first kind: no total told, the cache's and the reasoning always among.
    let first = dir.join("first").join("db.sqlite");
    std::fs::create_dir_all(first.parent().unwrap()).unwrap();
    let made = sqlite::Database::made(&first).unwrap();
    for sql in [
        "CREATE TABLE model_usage (id TEXT, session_id TEXT, turn_id TEXT, model_id TEXT, started_at INTEGER, completed_at INTEGER, duration_ms INTEGER, input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER, agent TEXT, mode TEXT)".to_string(),
        format!("INSERT INTO model_usage VALUES ('f1', 'z2', 't1', 'glm-4.6', {}, NULL, NULL, 1000, 300, 100, 600, 200, 'main', NULL)", NOON - hour),
    ] {
        made.rows(&sql).expect(&sql);
    }
    drop(made);
    let mut ledger = Ledger::default();
    ledger.refresh(&[(Tool::Glm, first.parent().unwrap().to_path_buf())], NOON);
    assert_eq!(spent(&ledger), vec![(Tool::Glm, "glm-4.6".to_string(), among)]);
    let _ = std::fs::remove_dir_all(dir);
}

/// An answer of MiniMax Code's, `id`, at `at` (as the runtime writes it: ms, or seconds), as it spent (`usage`).
fn mcode(id: &str, at: &str, usage: &str) -> String {
    format!(r#"{{"message_id":"{id}","turn_id":"t1","message":{{"role":"assistant","content":[{{"type":"text","text":"ok"}}],"provider":"minimax","model":"MiniMax-M2.5","usage":{usage},"timestamp":{at}}}}}"#) + "\n"
}

/// MiniMax Code's sessions: each answer counted once across the session's messages and its snapshots from before it
/// was compacted, its input with nothing from the cache among it, its reasoning among its output unless it is
/// counted beside it, counts told as words read as the numbers they are, a time in seconds read as one; the session
/// known by its manifest, named and placed in its folder by the runtime's database. Its data where MiniMax Code
/// keeps it: `.minimax`, `.mavis`, and each profile's beside them.
#[test]
fn reads_minimax_codes_sessions_once_across_their_compactions() {
    let dir = folder("mcode");
    let data = dir.join(".minimax").join("v2");
    let session = data.join("sessions").join("2026").join("11").join("18").join("10-00-00-000-session_bXZz");
    std::fs::create_dir_all(session.join("snapshots")).unwrap();
    std::fs::write(session.join("manifest.json"), r#"{"schemaVersion":1,"sessionId":"mvs_1","createdAtMs":1795000000000}"#).unwrap();
    let hour = 3_600_000;
    let ms = |at: u64| at.to_string();
    let plain = |input: u64| format!(r#"{{"input":{input},"output":20,"cacheRead":300,"cacheWrite":5,"totalTokens":0}}"#);
    append(&session.join("snapshots").join("g000000000000--c1.jsonl"), &[
        r#"{"message_id":"u1","turn_id":"t1","message":{"role":"user","content":"hi assistant","timestamp":1795000000000}}"#.to_string() + "\n",
        mcode("a", &ms(NOON - 3 * hour), &plain(700)),
        mcode("b", &ms(NOON - 2 * hour), &plain(800)),
    ].concat());
    append(&session.join("messages.jsonl"), &[
        r#"{"message_id":"s","turn_id":"t2:compaction","message":{"role":"compactionSummary","summary":"assistant"}}"#.to_string() + "\n",
        mcode("b", &ms(NOON - 2 * hour), &plain(800)),
        // (Its reasoning beside its output: the total counts it on top of the rest. Its time in seconds.)
        mcode("c", &((NOON - hour) / 1000).to_string(), r#"{"input":100,"output":24,"cacheRead":10,"reasoning":9,"totalTokens":143}"#),
        // (Neither input nor output told: its total, as input. Its counts as words, its cache told nested.)
        mcode("d", &ms(NOON - hour), r#"{"input":"0","output":0,"total_tokens":"42","cache":{"read":7,"write":3}}"#),
        // (Its reasoning among its output.)
        mcode("e", &ms(NOON - hour), r#"{"input":5,"output":24,"reasoning":9,"totalTokens":29}"#),
    ].concat());
    // (A session working in the runtime's own folder.)
    let other = data.join("sessions").join("2026").join("11").join("18").join("11-00-00-000-session_bXZy");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("manifest.json"), r#"{"sessionId":"mvs_2"}"#).unwrap();
    append(&other.join("messages.jsonl"), &mcode("f", &ms(NOON - hour), &plain(1)));
    let sqlite = data.join("sqlite");
    std::fs::create_dir_all(&sqlite).unwrap();
    let runtime = sqlite::Database::made(&sqlite.join("runtime-state.sqlite")).expect("Windows' SQLite");
    for sql in [
        "CREATE TABLE local_runtime_sessions (session_id TEXT PRIMARY KEY, title TEXT, workspace_dir TEXT, project_workspace_dir TEXT, is_default_workspace INTEGER NOT NULL DEFAULT 0)",
        r"INSERT INTO local_runtime_sessions VALUES ('mvs_1', 'Fix the build', 'E:\scratch', 'E:\app', 0)",
        r"INSERT INTO local_runtime_sessions VALUES ('mvs_2', 'In its own folder', 'C:\runtime', '', 1)",
    ] {
        runtime.rows(sql).expect(sql);
    }
    drop(runtime);
    let roots = [(Tool::MiniMax, data.join("sessions")), (Tool::MiniMax, sqlite.clone())];
    let mut ledger = Ledger::default();
    assert!(ledger.refresh(&roots, NOON));
    let spent_by = Tokens { input: 700 + 800 + 100 + 42 + 5 + 1, output: 20 + 20 + 33 + 24 + 20, cache_read: 300 + 300 + 10 + 7 + 300, cache_write: 5 + 5 + 3 + 5, reasoning: 9 + 9 };
    assert_eq!(spent(&ledger), vec![(Tool::MiniMax, "MiniMax-M2.5".to_string(), spent_by)]);
    let sessions = ledger.sessions_since(0);
    let mut sessions: Vec<_> = sessions.iter().map(|session| (session.id.as_str(), session.folder.as_deref(), session.title.as_deref())).collect();
    sessions.sort();
    assert_eq!(sessions, [("mvs_1", Some(r"E:\app"), Some("Fix the build")), ("mvs_2", None, Some("In its own folder"))]);
    // Where its data is kept: each of its folders, and none of another name.
    for name in [".mavis", ".minimax-work", ".mavis-code", ".minimaxx", ".minimax-"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    if ["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"].iter().all(|name| std::env::var_os(name).is_none()) {
        assert_eq!(minimax::data_dirs(Some(&dir)), [".minimax", ".mavis", ".mavis-code", ".minimax-work"].map(|name| dir.join(name)));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A line of WorkBuddy's: request `id` made at `at`, its prompt (`cached` of it from the cache), its answer (`thoughts`
/// of it thought) and its credits, as a call of a tool tells it.
fn workbuddy(id: &str, at: u64, session: &str, prompt: u64, cached: u64, answer: u64, thoughts: u64, credits: f64) -> String {
    format!(
        r#"{{"type":"function_call","timestamp":{at},"sessionId":"{session}","cwd":"D:\\shop","name":"Bash","providerData":{{"messageId":"{id}","traceId":"t","model":"glm-5.2","rawUsage":{{"prompt_tokens":{prompt},"completion_tokens":{answer},"total_tokens":{},"prompt_cache_hit_tokens":{cached},"prompt_cache_miss_tokens":{},"completion_thinking_tokens":{thoughts},"credit":{credits}}}}}}}"#,
        prompt + answer,
        prompt - cached
    ) + "\n"
}

/// WorkBuddy's sessions: each request counted once by its id, its prompt less what came from the cache, its thoughts
/// among its answer, its credits as told. What its agents spent told as the session's, once, and neither their titles
/// nor their folders as its own. A file kept beside a session is none. All of it as it was once kept and read again.
#[test]
fn reads_workbuddys_requests_and_those_of_its_agents() {
    let dir = folder("workbuddy");
    let project = dir.join("projects").join("d-shop");
    let file = project.join("s1.jsonl");
    let at = NOON - 3_600_000;
    append(&file, "{\"type\":\"message\",\"role\":\"user\",\"timestamp\":1795000000000,\"sessionId\":\"s1\",\"cwd\":\"D:\\\\shop\",\"content\":[{\"type\":\"input_text\",\"text\":\"<system-reminder>be brief</system-reminder>\"},{\"type\":\"input_text\",\"text\":\"fix the cart\\nplease\"}]}\n");
    append(&file, &workbuddy("m1", at, "s1", 1_000, 400, 300, 100, 2.14));
    // (Another call of the same answer, and the answer read again.)
    append(&file, "{\"type\":\"function_call\",\"timestamp\":1795000000001,\"sessionId\":\"s1\",\"providerData\":{\"messageId\":\"m1\",\"model\":\"glm-5.2\"}}\n");
    append(&file, &workbuddy("m1", at, "s1", 1_000, 400, 300, 100, 2.14));
    // (As another maker's model tells it, what it wrote to the cache too, free of charge.)
    append(&file, &format!("{{\"type\":\"message\",\"role\":\"assistant\",\"timestamp\":{at},\"sessionId\":\"s1\",\"providerData\":{{\"messageId\":\"m2\",\"model\":\"claude\",\"rawUsage\":{{\"prompt_tokens\":500,\"completion_tokens\":50,\"total_tokens\":550,\"prompt_tokens_details\":{{\"cached_tokens\":200,\"cached_creation_tokens\":100}},\"completion_tokens_details\":{{\"reasoning_tokens\":20}},\"credit\":0}}}}}}\n"));
    // (What an agent was charged, told again here, and what it spent, in its own record.)
    append(&file, &format!("{{\"type\":\"credit-usage\",\"id\":\"c1\",\"timestamp\":{at},\"providerData\":{{\"credit\":3.3,\"rawUsage\":{{\"credit\":3.3}},\"source\":\"team_member\",\"messageId\":\"x\"}}}}\n"));
    let agent = project.join("s1").join("subagents").join("agent-a.jsonl");
    append(&agent, "{\"type\":\"message\",\"role\":\"user\",\"timestamp\":1795000000000,\"sessionId\":\"inner\",\"cwd\":\"D:\\\\elsewhere\",\"content\":\"look for the tests\"}\n");
    append(&agent, &workbuddy("a1", at, "inner", 200, 0, 80, 0, 3.3));
    append(&project.join("s1").join("files").join("kept.jsonl"), &workbuddy("k1", at, "s1", 9_000, 0, 9_000, 0, 9.0));
    let mut ledger = Ledger::default();
    let roots = [(Tool::WorkBuddy, dir.join("projects"))];
    assert!(ledger.refresh(&roots, NOON));
    let told = |ledger: &Ledger| {
        let mut spent = spent(ledger);
        spent.sort_by(|a, b| a.1.cmp(&b.1));
        let sessions: Vec<_> = ledger.sessions_since(0).into_iter().map(|session| (session.id.clone(), session.folder.clone(), session.title.clone(), session.spent_between(0, NOON))).collect();
        let credits: Vec<_> = ledger.credits_between(0, NOON).into_iter().map(|(tool, credits)| (tool, (credits * 100.0).round())).collect();
        (spent, sessions, credits)
    };
    let expected = (
        vec![
            (Tool::WorkBuddy, "claude".to_string(), Tokens { input: 200, output: 50, cache_read: 200, cache_write: 100, reasoning: 20 }),
            (Tool::WorkBuddy, "glm-5.2".to_string(), Tokens { input: 600 + 200, output: 300 + 80, cache_read: 400, cache_write: 0, reasoning: 100 }),
        ],
        vec![("s1".to_string(), Some("D:\\shop".to_string()), Some("fix the cart".to_string()), 1_300 + 550 + 280)],
        vec![(Tool::WorkBuddy, 544.0)],
    );
    assert_eq!(told(&ledger), expected);
    // (Kept, read again, and kept as a part after what was kept whole.)
    let kept = folder("workbuddy-kept");
    // (Enough of another day's before it that what is added is a part of its own.)
    let long: String = (0..2_000).map(|n| workbuddy(&format!("n{n}"), 1, "s0", 1, 0, 1, 0, 1.0).replacen(":1,", &format!(":{},", at - DAY_MS), 1)).collect();
    append(&project.join("s0.jsonl"), &long);
    assert!(ledger.refresh(&roots, NOON));
    let today = |ledger: &Ledger| ledger.credits_between(at, NOON).into_iter().map(|(_, credits)| (credits * 100.0).round()).sum::<f64>();
    ledger.save(&kept).unwrap();
    let whole = std::fs::read(kept.join(FILE)).unwrap();
    let mut again = Ledger::load(&kept).unwrap();
    assert_eq!((told(&again), today(&again)), (told(&ledger), 544.0));
    append(&file, "{\"type\":\"ai-title\",\"aiTitle\":\"The cart\",\"sessionId\":\"s1\"}\n");
    append(&file, &workbuddy("m3", at + 60_000, "s1", 10, 0, 5, 0, 0.56));
    assert!(again.refresh(&roots, NOON));
    again.save(&kept).unwrap();
    assert!(kept.join(PARTS).exists() && std::fs::read(kept.join(FILE)).unwrap() == whole, "kept as a part");
    let loaded = Ledger::load(&kept).unwrap();
    let (_, sessions, _) = told(&loaded);
    assert_eq!((sessions[0].2.as_deref(), sessions[0].3, today(&loaded)), (Some("The cart"), 2_145, 600.0));
    // (Let go of with the days before those kept, there too.)
    assert!(again.refresh(&[], NOON + (KEPT_DAYS + 1) * DAY_MS));
    again.save(&kept).unwrap();
    assert!(again.credits.is_empty() && Ledger::load(&kept).unwrap().credits.is_empty());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(kept);
}

/// A record is a session's own, or one of its agents', however deep, by where it is, another file is none's.
#[test]
fn a_workbuddy_record_is_told_by_where_it_is() {
    let of = |path: &str| workbuddy::session_of(&PathBuf::from(path.replace('/', std::path::MAIN_SEPARATOR_STR)));
    assert_eq!(of("h/.workbuddy/projects/p/s1.jsonl"), Some(("s1".into(), false)));
    assert_eq!(of("h/.codebuddy/projects/p/s1/subagents/agent-a.jsonl"), Some(("s1".into(), true)));
    assert_eq!(of("h/.workbuddy/projects/p/s1/subagents/agent-a/more.jsonl"), Some(("s1".into(), true)));
    assert_eq!(of("h/.workbuddy/projects/p/s1/files/kept.jsonl"), None);
    assert_eq!(of("h/.workbuddy/projects/p/s1/files/subagents/kept.jsonl"), None);
    assert_eq!(of("h/.workbuddy/projects/subagents/s1.jsonl"), Some(("s1".into(), false)));
    assert_eq!(of("h/.workbuddy/projects/stray.jsonl"), None);
}

/// A session's model is the one it spent by last, though a record of what it spent before is read after.
#[test]
fn a_sessions_model_is_the_last_it_spent_by() {
    let mut ledger = Ledger::default();
    let spent = |id: u64, at: u64, model: &str| Told::Spent { key: id, at, session: "s".into(), model: model.into(), tokens: Tokens { input: 1, ..Tokens::default() } };
    for (id, at, model) in [(1, NOON - 60_000, "glm"), (2, NOON - 3_600_000, "claude")] {
        ledger.take(Tool::WorkBuddy, spent(id, at, model), 0, NOON);
    }
    let session = ledger.sessions_since(0)[0];
    assert_eq!((session.model.as_deref(), session.last), (Some("glm"), NOON - 60_000));
}
