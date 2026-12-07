//! The phone's page of a paired PC, asked through this PC's helper as a phone asks its own remote (see the helper's
//! `/page`): how that PC is, and what a phone controlling it does, for the settings' picture of the phone's page.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// How long an answer is waited for: the helper's own wait for that PC (`PAGE_FOR` there), and a little more.
const WAITS: Duration = Duration::from_secs(12);

/// The asks waiting for their answer, by their number.
static WAITING: LazyLock<Mutex<HashMap<u64, Sender<Option<Value>>>>> = LazyLock::new(Mutex::default);

/// The phone's page of the paired PC `pc` asked `method` `path` (with `body`, JSON, where there is one) as a phone asks
/// its own remote: what it answered (as a phone is answered, with whether this PC may control it), waited for here;
/// none where it did not answer, refused, or the helper is not there.
pub fn ask(pc: &str, method: &str, path: &str, body: &str) -> Option<Value> {
    static JOBS: AtomicU64 = AtomicU64::new(1);
    let body = if body.is_empty() { Value::Null } else { serde_json::from_str(body).ok()? };
    let job = JOBS.fetch_add(1, Ordering::Relaxed);
    let (answer, answered) = channel();
    WAITING.lock().unwrap().insert(job, answer);
    let asked = crate::nearby::command(&json!({ "kind": "page", "job": job, "pc": pc, "ask": { "method": method, "path": path, "body": body } }));
    let answer = if asked { answered.recv_timeout(WAITS).ok().flatten() } else { None };
    WAITING.lock().unwrap().remove(&job);
    answer
}

/// The helper told what the page asked as `job` answered (none: it did not).
pub fn answered(job: u64, answer: Option<Value>) {
    if let Some(waiting) = WAITING.lock().unwrap().remove(&job) {
        let _ = waiting.send(answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer goes to the ask waiting for it, and to no other.
    #[test]
    fn an_answer_goes_to_its_ask() {
        let (first, first_answered) = channel();
        let (second, second_answered) = channel();
        WAITING.lock().unwrap().extend([(901, first), (902, second)]);
        answered(902, Some(json!({ "name": "LAB" })));
        answered(903, Some(json!({})));
        assert_eq!(second_answered.try_recv().unwrap(), Some(json!({ "name": "LAB" })));
        assert!(first_answered.try_recv().is_err());
        answered(901, None);
        assert_eq!(first_answered.try_recv().unwrap(), None);
        assert!(!WAITING.lock().unwrap().contains_key(&901));
    }
}
