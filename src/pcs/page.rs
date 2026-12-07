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

/// Why the page of a paired PC did not answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// It was not reached (nor this PC's helper, where it is not there), or the ask was turned away here.
    Unreached,
    /// Its Glance is from before a PC could ask for the page: it has none.
    Outdated,
    /// It does not let this PC view it, or do what was asked.
    Refused,
}

impl Why {
    /// Why, as the helper says it (see its `Event::Paged`).
    pub fn said(why: Option<&str>) -> Self {
        match why {
            Some("outdated") => Why::Outdated,
            Some("refused") => Why::Refused,
            _ => Why::Unreached,
        }
    }
}

/// The asks waiting for their answer, by their number.
static WAITING: LazyLock<Mutex<HashMap<u64, Sender<Result<Value, Why>>>>> = LazyLock::new(Mutex::default);

/// The phone's page of the paired PC `pc` asked `method` `path` (with `body`, JSON, where there is one) as a phone asks
/// its own remote: what it answered (as a phone is answered, with whether this PC may control it), waited for here, or
/// why it did not.
pub fn ask(pc: &str, method: &str, path: &str, body: &str) -> Result<Value, Why> {
    static JOBS: AtomicU64 = AtomicU64::new(1);
    let body = if body.is_empty() { Value::Null } else { serde_json::from_str(body).map_err(|_| Why::Refused)? };
    let job = JOBS.fetch_add(1, Ordering::Relaxed);
    let (answer, answered) = channel();
    WAITING.lock().unwrap().insert(job, answer);
    let asked = crate::nearby::command(&json!({ "kind": "page", "job": job, "pc": pc, "ask": { "method": method, "path": path, "body": body } }));
    let answer = if asked { answered.recv_timeout(WAITS).unwrap_or(Err(Why::Unreached)) } else { Err(Why::Unreached) };
    WAITING.lock().unwrap().remove(&job);
    answer
}

/// The helper told what the page asked as `job` answered, or why it did not.
pub fn answered(job: u64, answer: Result<Value, Why>) {
    if let Some(waiting) = WAITING.lock().unwrap().remove(&job) {
        let _ = waiting.send(answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why the helper says the page did not answer: what it does not name, not reached.
    #[test]
    fn why_is_read_as_the_helper_says_it() {
        assert_eq!([Some("outdated"), Some("refused"), Some("unreached"), None].map(Why::said), [Why::Outdated, Why::Refused, Why::Unreached, Why::Unreached]);
    }

    /// An answer goes to the ask waiting for it, and to no other.
    #[test]
    fn an_answer_goes_to_its_ask() {
        let (first, first_answered) = channel();
        let (second, second_answered) = channel();
        WAITING.lock().unwrap().extend([(901, first), (902, second)]);
        answered(902, Ok(json!({ "name": "LAB" })));
        answered(903, Ok(json!({})));
        assert_eq!(second_answered.try_recv().unwrap(), Ok(json!({ "name": "LAB" })));
        assert!(first_answered.try_recv().is_err());
        answered(901, Err(Why::Outdated));
        assert_eq!(first_answered.try_recv().unwrap(), Err(Why::Outdated));
        assert!(!WAITING.lock().unwrap().contains_key(&901));
    }
}
