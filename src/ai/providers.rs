//! The AI providers' accounts, read by the user's keys (see `keys`), each from its provider alone: their plans'
//! windows (how much of each is used, when it starts again) and their balances (what is left, what was spent today).
//!
//! Which of each provider's endpoints tell what, how their answers are read, and how Volcengine's requests are signed
//! follow token-monitor (https://github.com/Javis603/token-monitor, MIT License, Copyright (c) 2026 Javis), its
//! readers ported here; its licence is in `licenses/`. Moonshot's balance is read as its own documentation gives.
//! Nothing is read that would spend from an account (token-monitor reads Volcengine Ark's request limits by asking
//! its models for an answer: not here).

use serde_json::Value;

use super::{Balance, Failed, Limit, Tool, Window};

/// One of what a provider's account is read by: its key's name among the keys given (see `keys`), and the
/// environment variables its own tools read it from, the first of them first.
pub struct Field {
    pub id: &'static str,
    pub env: &'static [&'static str],
}

/// A provider whose account is read by the user's keys, or by the sign-in its own tool keeps on this PC (see
/// `signin`): which tool it is, what keys it is read by, the sign-in, and how it is read.
pub struct Provider {
    pub tool: Tool,
    pub fields: &'static [Field],
    /// The sign-in its tool keeps here at a moment, as a secret its reading is handed (none: none kept), where its
    /// tool keeps one.
    local: Option<fn(u64) -> Option<String>>,
    read: fn(&Sign, u64) -> Result<Vec<Limit>, Failed>,
}

/// What an account is read by: the user's keys (one for each of its provider's fields, else none), and the sign-in
/// its tool keeps here.
#[derive(Hash, Debug)]
pub struct Sign {
    pub keys: Vec<String>,
    pub local: Option<String>,
}

impl Provider {
    /// Its account read as `sign` lets it be at `now`: a limit, or more than one (Google's, one for each group of its
    /// models).
    pub fn read(&self, sign: &Sign, now: u64) -> Result<Vec<Limit>, Failed> {
        (self.read)(sign, now)
    }

    /// Its keys, where each of its fields has one (from the environment, or as given).
    pub fn keys(&self) -> Option<Vec<String>> {
        self.fields.iter().map(|field| super::keys::key(field.id, field.env)).collect()
    }

    /// What its account is read by now: its keys where they are given, and its tool's sign-in here; none, where
    /// neither is.
    pub fn sign(&self) -> Option<Sign> {
        let keys = if self.fields.is_empty() { Vec::new() } else { self.keys().unwrap_or_default() };
        let local = self.local.and_then(|local| local(crate::station::now_ms()));
        (!keys.is_empty() || local.is_some()).then_some(Sign { keys, local })
    }

    /// Whether its tool is signed in here (its account is read with no key given).
    pub fn signed_in(&self) -> bool {
        self.local.is_some_and(|local| local(crate::station::now_ms()).is_some())
    }

    /// Whether its account may be read by its tool's sign-in here (whether or not it is signed in now).
    pub fn signs_in(&self) -> bool {
        self.local.is_some()
    }
}

/// A provider read by its keys alone, its reading of them `read`.
macro_rules! by_keys {
    ($read:ident) => {
        |sign: &Sign, now: u64| $read(&sign.keys, now).map(|limit| vec![limit])
    };
}

/// Antigravity's sign-in: its server's, while it runs.
fn antigravity(_: u64) -> Option<String> {
    super::signin::antigravity()
}

/// The providers, as the AI component lists them.
pub const ALL: [Provider; 10] = [
    Provider { tool: Tool::DeepSeek, fields: &[Field { id: "deepseek", env: &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"] }], local: None, read: by_keys!(deepseek) },
    Provider { tool: Tool::Kimi, fields: &[Field { id: "kimi", env: &["KIMI_CODE_API_KEY"] }], local: Some(super::signin::kimi), read: kimi_signed },
    Provider { tool: Tool::Moonshot, fields: &[Field { id: "moonshot", env: &["MOONSHOT_API_KEY"] }], local: None, read: by_keys!(moonshot) },
    Provider { tool: Tool::Glm, fields: &[Field { id: "glm", env: &["ZAI_API_KEY", "Z_AI_API_KEY", "GLM_API_KEY", "ZHIPU_API_KEY", "GLM_CODING_KEY"] }], local: None, read: by_keys!(glm) },
    Provider { tool: Tool::MiniMax, fields: &[Field { id: "minimax", env: &["MINIMAX_CODING_API_KEY", "MINIMAX_API_KEY"] }], local: None, read: by_keys!(minimax) },
    Provider {
        tool: Tool::Volcengine,
        fields: &[
            Field { id: "volcengine-access", env: &["VOLCENGINE_ACCESS_KEY_ID", "VOLCENGINE_ACCESS_KEY", "VOLC_ACCESSKEY"] },
            Field { id: "volcengine-secret", env: &["VOLCENGINE_SECRET_ACCESS_KEY", "VOLCENGINE_SECRET_KEY", "VOLC_SECRETKEY"] },
        ],
        local: None,
        read: by_keys!(volcengine),
    },
    Provider { tool: Tool::OpenRouter, fields: &[Field { id: "openrouter", env: &["OPENROUTER_API_KEY"] }], local: None, read: by_keys!(openrouter) },
    Provider { tool: Tool::Google, fields: &[], local: Some(antigravity), read: google },
    Provider { tool: Tool::Grok, fields: &[Field { id: "xai-management", env: &["XAI_MANAGEMENT_API_KEY", "XAI_MANAGEMENT_KEY"] }], local: Some(super::signin::grok), read: grok },
    Provider { tool: Tool::Cursor, fields: &[], local: Some(super::signin::cursor), read: cursor },
];

/// The page of provider `tool`'s site its keys are made at, as Glance is read in Chinese (`zh`: its site in China)
/// or not (its site abroad, where it has one).
pub fn key_page(tool: Tool, zh: bool) -> &'static str {
    match (tool, zh) {
        (Tool::DeepSeek, _) => "https://platform.deepseek.com/api_keys",
        (Tool::Kimi, _) => "https://www.kimi.com/code/console",
        (Tool::Moonshot, true) => "https://platform.kimi.com/console/api-keys",
        (Tool::Moonshot, false) => "https://platform.kimi.ai/console/api-keys",
        (Tool::Glm, true) => "https://bigmodel.cn/apikey/coding-plan-per",
        (Tool::Glm, false) => "https://z.ai/manage-apikey/apikey-list",
        (Tool::MiniMax, true) => "https://platform.minimaxi.com/console/plan",
        (Tool::MiniMax, false) => "https://platform.minimax.io/console/plan",
        (Tool::Volcengine, _) => "https://console.volcengine.com/iam/keymanage",
        (Tool::OpenRouter, _) => "https://openrouter.ai/settings/keys",
        (Tool::Grok, _) => "https://console.x.ai",
        _ => "",
    }
}

/// The provider `tool` is, where it is one.
pub fn of(tool: Tool) -> Option<&'static Provider> {
    ALL.iter().find(|provider| provider.tool == tool)
}

/// What `url` answered to the request with `headers` (`sent` POSTed): its status, and its body as JSON (null where it
/// is not that). Not reached: unavailable.
fn ask(url: &str, headers: &[(&str, &str)], sent: Option<&[u8]>) -> Result<(u32, Value), Failed> {
    let (status, body) = crate::update::answer_keyed(url, headers, sent).ok_or(Failed::Unavailable)?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// A status answered: through where it is one of success, else what failed (`forbidden` too a key refused).
fn passed(status: u32, forbidden: bool) -> Result<(), Failed> {
    match status {
        200..=299 => Ok(()),
        401 => Err(Failed::Key),
        403 if forbidden => Err(Failed::Key),
        429 => Err(Failed::Limited),
        _ => Err(Failed::Unavailable),
    }
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

/// A number, written as one or as a string of one.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }.filter(|number: &f64| number.is_finite())
}

/// A moment (ms since 1970): an ISO 8601 time, or a count, of seconds where it is below `seconds_below`, else of ms.
fn moment(value: &Value, seconds_below: f64) -> Option<u64> {
    if let Some(text) = value.as_str().filter(|text| text.contains('T')) {
        return super::moment(text);
    }
    let count = number(value).filter(|count| *count > 0.0)?;
    Some(if count < seconds_below { count * 1000.0 } else { count } as u64)
}

/// A share used, from 0 to 100.
fn share(used: f64) -> f32 {
    used.clamp(0.0, 100.0) as f32
}

/// An account's limit as it was read at `now`.
fn limit(tool: Tool, plan: Option<String>, windows: Vec<Window>, balance: Option<Balance>, now: u64) -> Limit {
    let id = of(tool).map_or("", |provider| provider.fields[0].id);
    Limit { tool, id: id.into(), name: None, plan, windows, balance, told: now }
}

// DeepSeek: what is left of its balance (as its API tells it), today's spending counted from one reading to the next.

fn deepseek(keys: &[String], now: u64) -> Result<Limit, Failed> {
    let (status, body) = ask("https://api.deepseek.com/user/balance", &[("Authorization", &bearer(&keys[0]))], None)?;
    passed(status, false)?;
    let balance = deepseek_balance(&body).map_err(|_| unread(Tool::DeepSeek, "/user/balance", &body))?;
    Ok(limit(Tool::DeepSeek, None, Vec::new(), Some(balance), now))
}

/// The balance of the answer `body`: of its currencies, the one with the most left (the dollar first among equals),
/// else with none left the dollar's, else the first.
fn deepseek_balance(body: &Value) -> Result<Balance, Failed> {
    let rows: Vec<(String, f64)> = body["balance_infos"]
        .as_array()
        .ok_or(Failed::Unavailable)?
        .iter()
        .filter_map(|row| Some((row["currency"].as_str()?.trim().to_uppercase(), number(&row["total_balance"])?)))
        .filter(|(currency, _)| !currency.is_empty())
        .collect();
    let funded = rows.iter().filter(|(_, amount)| *amount > 0.0).max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| (a.0 == "USD").cmp(&(b.0 == "USD"))));
    let (currency, amount) = funded.or_else(|| rows.iter().find(|(currency, _)| currency == "USD")).or(rows.first()).ok_or(Failed::Unavailable)?;
    Ok(Balance { currency: currency.clone(), amount: Some(*amount), today: None, since: None, spent: None })
}

// Moonshot AI's open platform: its balance, on the platform in China (in yuan) or abroad (in dollars), whichever
// knows the key.

fn moonshot(keys: &[String], now: u64) -> Result<Limit, Failed> {
    let auth = bearer(&keys[0]);
    let mut failed = Failed::Unavailable;
    for (host, currency) in [("https://api.moonshot.cn", "CNY"), ("https://api.moonshot.ai", "USD")] {
        let (status, body) = ask(&format!("{host}/v1/users/me/balance"), &[("Authorization", &auth)], None)?;
        match passed(status, true) {
            Ok(()) => {
                let balance = moonshot_balance(&body, currency).map_err(|_| unread(Tool::Moonshot, "/v1/users/me/balance", &body))?;
                return Ok(limit(Tool::Moonshot, None, Vec::new(), Some(balance), now));
            }
            // (A key of the other platform's.)
            Err(Failed::Key) => failed = Failed::Key,
            Err(other) => return Err(other),
        }
    }
    Err(failed)
}

fn moonshot_balance(body: &Value, currency: &str) -> Result<Balance, Failed> {
    let amount = number(&body["data"]["available_balance"]).ok_or(Failed::Unavailable)?;
    Ok(Balance { currency: currency.into(), amount: Some(amount), today: None, since: None, spent: None })
}

// OpenRouter: the account's credits (what was paid in, less what was spent), and the key's own: what it spent today
// and its limit.

fn openrouter(keys: &[String], now: u64) -> Result<Limit, Failed> {
    let auth = bearer(&keys[0]);
    let headers = [("Authorization", auth.as_str()), ("HTTP-Referer", "https://glancepc.com"), ("X-Title", "Glance")];
    let key = ask("https://openrouter.ai/api/v1/key", &headers, None).and_then(|(status, body)| passed(status, true).map(|()| body));
    let credits = ask("https://openrouter.ai/api/v1/credits", &headers, None).and_then(|(status, body)| passed(status, true).map(|()| body));
    match (&key, &credits) {
        (Err(a), Err(b)) => Err(if *a == Failed::Key && *b == Failed::Key {
            Failed::Key
        } else if [a, b].contains(&&Failed::Limited) {
            Failed::Limited
        } else {
            Failed::Unavailable
        }),
        _ => {
            let (windows, plan, today) = key.as_ref().map_or((Vec::new(), None, None), openrouter_key);
            let amount = credits.as_ref().ok().and_then(|body| Some((number(&body["data"]["total_credits"])? - number(&body["data"]["total_usage"])?).max(0.0)));
            Ok(limit(Tool::OpenRouter, plan, windows, Some(Balance { currency: "USD".into(), amount, today, since: None, spent: None }), now))
        }
    }
}

/// The key's limit as a window (how long it lasts, none told: a limit that never starts again, of no length), its
/// plan, and what it spent today (as OpenRouter's day is).
fn openrouter_key(body: &Value) -> (Vec<Window>, Option<String>, Option<f64>) {
    let data = &body["data"];
    let (minutes, used_in) = match data["limit_reset"].as_str() {
        Some("daily") => (1440, "usage_daily"),
        Some("weekly") => (10080, "usage_weekly"),
        Some("monthly") => (43200, "usage_monthly"),
        _ => (0, "usage"),
    };
    let window = number(&data["limit"]).filter(|limit| *limit > 0.0).and_then(|limit| {
        let used = match number(&data["limit_remaining"]) {
            Some(remaining) => limit - remaining,
            None => number(&data[used_in])? + if data["include_byok_in_limit"] == true { number(&data[format!("byok_{used_in}")]).unwrap_or(0.0) } else { 0.0 },
        };
        Some(Window { minutes, used: share(used / limit * 100.0), resets: None })
    });
    let plan = match (data["is_management_key"].as_bool(), data["is_free_tier"].as_bool()) {
        (Some(true), _) => Some("Management".into()),
        (_, Some(true)) => Some("Free".into()),
        _ => None,
    };
    (window.into_iter().collect(), plan, number(&data["usage_daily"]).map(|spent| spent.max(0.0)))
}

// Codex: the ChatGPT account's limits, asked as Codex asks for them (`/wham/usage`), with the sign-in Codex keeps.

/// Codex's limits as the ChatGPT account signed in with `token` (of account `account`, where it names one) tells them
/// at `now`.
pub fn codex(token: &str, account: Option<&str>, now: u64) -> Result<Limit, Failed> {
    let authorization = bearer(token);
    let mut headers = vec![("Authorization", authorization.as_str())];
    headers.extend(account.map(|account| ("chatgpt-account-id", account)));
    let (status, body) = ask("https://chatgpt.com/backend-api/wham/usage", &headers, None)?;
    passed(status, true)?;
    codex_limit(&body, now).ok_or_else(|| unread(Tool::Codex, "/wham/usage", &body))
}

/// The account's own limit the answer `body` tells, as it stood at `now`: its plan, and its windows (each how long it
/// is, how much of it is used, when it starts again), none where it says it has none (`rate_limit` null: what was told
/// before of its windows no longer stands). None where it is no answer of the account's usage (no `rate_limit` at all).
fn codex_limit(body: &Value, now: u64) -> Option<Limit> {
    body.get("rate_limit")?;
    let window = |window: &Value| -> Option<Window> {
        let seconds = number(&window["limit_window_seconds"]).filter(|seconds| *seconds > 0.0)?;
        let used = number(&window["used_percent"])?;
        let resets = number(&window["reset_at"]).filter(|at| *at > 0.0).map(|at| at as u64 * 1000).or_else(|| number(&window["reset_after_seconds"]).map(|after| now + after.max(0.0) as u64 * 1000));
        Some(Window { minutes: (seconds / 60.0).round() as u32, used: share(used), resets })
    };
    let windows: Vec<Window> = ["primary_window", "secondary_window"].iter().filter_map(|name| window(&body["rate_limit"][*name])).collect();
    let plan = body["plan_type"].as_str().filter(|plan| !plan.is_empty() && *plan != "unknown").map(str::to_string);
    Some(Limit { tool: Tool::Codex, id: super::codex::ACCOUNT_LIMIT.into(), name: None, plan, windows, balance: None, told: now })
}

// Kimi Code: its plan's windows, by the user's key, else by the sign-in Kimi Code keeps here (with what device it is,
// as Kimi Code's own requests say).

fn kimi_signed(sign: &Sign, now: u64) -> Result<Vec<Limit>, Failed> {
    match (sign.keys.first(), &sign.local) {
        (Some(key), _) => kimi(key, &[], now),
        (None, Some(token)) => kimi(token, &super::signin::kimi_device(), now),
        (None, None) => Err(Failed::Key),
    }
    .map(|limit| vec![limit])
}

fn kimi(token: &str, device: &[(&str, String)], now: u64) -> Result<Limit, Failed> {
    let authorization = bearer(token);
    let mut headers = vec![("Authorization", authorization.as_str())];
    headers.extend(device.iter().map(|(name, value)| (*name, value.as_str())));
    let (status, body) = ask("https://api.kimi.com/coding/v1/usages", &headers, None)?;
    passed(status, true)?;
    let windows = kimi_windows(&body);
    if windows.is_empty() {
        return Err(unread(Tool::Kimi, "/coding/v1/usages", &body));
    }
    Ok(limit(Tool::Kimi, None, windows, None, now))
}

/// The windows of the answer `body` (or its `data`): the week's (`usage`), the rate limits' (`limits`, each by its
/// length), the five hours' and the month's (`usages`), each length once, the first told of it kept.
fn kimi_windows(body: &Value) -> Vec<Window> {
    let body = if body["data"].is_object() { &body["data"] } else { body };
    let mut windows: Vec<Window> = Vec::new();
    let mut add = |window: Option<Window>| {
        if let Some(window) = window.filter(|window| !windows.iter().any(|had| had.minutes == window.minutes)) {
            windows.push(window);
        }
    };
    // A detail's share used: of what it is limited to, what was used, else what is not left.
    let detail = |detail: &Value, minutes: u32| -> Option<Window> {
        let limit = number(&detail["limit"]).filter(|limit| *limit > 0.0)?;
        let used = number(&detail["used"]).or_else(|| Some(limit - number(&detail["remaining"])?))?;
        let resets = ["resetTime", "reset_time", "resetAt", "reset_at"].iter().find_map(|key| moment(&detail[*key], 2e10));
        Some(Window { minutes, used: share(used / limit * 100.0), resets })
    };
    if body["usage"].is_object() {
        let hours = body["usage"]["name"].as_str().is_some_and(|name| ["hour", "小时"].iter().any(|word| name.to_lowercase().contains(word)));
        add(detail(&body["usage"], if hours { 300 } else { 10080 }));
    }
    for entry in body["limits"].as_array().into_iter().flatten() {
        let window = &entry["window"];
        let unit = window["timeUnit"].as_str().unwrap_or_default().to_uppercase();
        let by = [("MIN", 1.0), ("HOUR", 60.0), ("DAY", 1440.0), ("WEEK", 10080.0), ("MONTH", 43200.0)].iter().find(|(name, _)| unit.contains(name)).map(|(_, by)| *by);
        let minutes = number(&window["duration"]).zip(by).map(|(duration, by)| (duration * by) as u32).filter(|minutes| *minutes > 0);
        if let Some(minutes) = minutes {
            add(detail(&entry["detail"], minutes));
        }
    }
    let ratio = |pool: &Value, minutes: u32| -> Option<Window> {
        let ratio = number(&pool["used_ratio"]).filter(|ratio| *ratio >= 0.0)?;
        Some(Window { minutes, used: share(ratio * 100.0), resets: moment(&pool["reset_time"], 2e10) })
    };
    add(ratio(&body["usages"]["limit_5h"], 300));
    add(ratio(&body["usages"]["limit_month_total"], 43200));
    windows.sort_by_key(|window| window.minutes);
    windows
}

// Zhipu's GLM Coding Plan: its windows and its plan, and the account's balance, on bigmodel.cn (in yuan) or Z.ai's
// abroad (in dollars), whichever knows the key.

/// Which platform last knew the key (0: bigmodel.cn, 1: Z.ai), asked first.
static GLM_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const GLM: [(&str, &str); 2] = [("https://open.bigmodel.cn", "CNY"), ("https://api.z.ai", "USD")];
/// What is asked of each: its plan's windows, its subscriptions, the account's balance.
const GLM_QUOTA: &str = "/api/monitor/usage/quota/limit";
const GLM_SUBSCRIPTIONS: &str = "/api/biz/subscription/list";
const GLM_BALANCE: &str = "/api/biz/account/query-customer-account-report";

fn glm(keys: &[String], now: u64) -> Result<Limit, Failed> {
    use std::sync::atomic::Ordering;
    let auth = bearer(&keys[0]);
    let asked = |at: usize, path: &str| {
        ask(&format!("{}{path}", GLM[at].0), &[("Authorization", &auth)], None).and_then(|(status, body)| {
            passed(status, true)?;
            // (Its gateway answers a key refused with a code of its own.)
            match body["code"].as_i64() {
                Some(401 | 403) => Err(Failed::Key),
                _ => Ok(body),
            }
        })
    };
    let (read, at) = glm_read(asked, GLM_AT.load(Ordering::Relaxed), now);
    if let Some(at) = at {
        GLM_AT.store(at, Ordering::Relaxed);
    }
    read
}

/// GLM's account at `now` as `asked` answers (what platform `at` of `GLM` answers to a path), platform `first` asked
/// first; and the platform that told it. Its plan's windows, of the first platform holding one for the key (a key of
/// one's is known to the other), with the account's balance there; else, neither holding one, the balance the first
/// that knew the key tells, with no plan and no windows (as a plan not held). One holding none, the other not
/// reached: not reached (its plan may be there).
fn glm_read(asked: impl Fn(usize, &str) -> Result<Value, Failed>, first: usize, now: u64) -> (Result<Limit, Failed>, Option<usize>) {
    let mut failed = Failed::Unavailable;
    let mut unplanned = None;
    for at in [first, 1 - first] {
        let quota = match asked(at, GLM_QUOTA) {
            Ok(quota) => quota,
            Err(Failed::Key) => {
                failed = Failed::Key;
                continue;
            }
            Err(other) => return (Err(other), None),
        };
        let balance = || {
            let amount = asked(at, GLM_BALANCE).ok().and_then(|body| number(&body["data"]["availableBalance"]))?;
            Some(Balance { currency: GLM[at].1.into(), amount: Some(amount.max(0.0)), today: None, since: None, spent: None })
        };
        let subscriptions = asked(at, GLM_SUBSCRIPTIONS);
        let windows = glm_windows(&quota);
        if !windows.is_empty() {
            let plan = subscriptions.ok().and_then(|body| glm_plan(&body));
            return (Ok(limit(Tool::Glm, plan, windows, balance(), now)), Some(at));
        }
        let subscriptions = match subscriptions {
            Ok(body) => body,
            Err(other) => return (Err(other), None),
        };
        // No plan here: its windows refused, none of its subscriptions in force.
        match (quota["success"] == false, glm_held(&subscriptions)) {
            (true, Some(false)) => {
                unplanned = unplanned.or_else(|| Some((limit(Tool::Glm, None, Vec::new(), balance(), now), at)));
            }
            (_, held) => {
                if held.is_none() {
                    unread(Tool::Glm, GLM_SUBSCRIPTIONS, &subscriptions);
                }
                return (Err(unread(Tool::Glm, GLM_QUOTA, &quota)), None);
            }
        }
    }
    match unplanned {
        Some((limit, at)) => (Ok(limit), Some(at)),
        None => (Err(failed), None),
    }
}

/// Whether the answer of its subscriptions holds one in force; none where it is no answer of them: not said to have
/// succeeded, or a subscription in it without its status.
fn glm_held(body: &Value) -> Option<bool> {
    let rows = body["data"].as_array().filter(|_| body["success"] == true)?;
    rows.iter().all(|row| row["status"].is_string()).then(|| rows.iter().any(|row| row["status"] == "VALID"))
}

/// An answer `body` of `tool`'s to what was `asked` that does not tell what it was asked for, noted in the log by
/// its shape (see `shape`): taken as the provider not reached.
fn unread(tool: Tool, asked: &str, body: &Value) -> Failed {
    crate::journal::note(format!("AI {tool:?}: {asked} not read: {}", shape(body)));
    Failed::Unavailable
}

/// The shape of an answer `body`, as it is noted where it is not read: its keys, in order, and the kinds of their
/// values (`str`, `num`), the values only of keys that tell what kind of answer it is (see `CLASSIFYING`) and of
/// truths and nulls, never what tells of the account; an array's elements each kind once (`|` between), with how
/// many there were.
fn shape(body: &Value) -> String {
    shape_under(body, false)
}

/// Keys whose values tell what kind of answer it is, not what of the account: written as they are in its shape.
const CLASSIFYING: [&str; 11] = ["code", "Code", "success", "status", "Status", "status_code", "type", "unit", "level", "Level", "model_name"];

fn shape_under(value: &Value, told: bool) -> String {
    match value {
        Value::Null | Value::Bool(_) => value.to_string(),
        Value::Number(_) | Value::String(_) if told => value.to_string(),
        Value::Number(_) => "num".into(),
        Value::String(_) => "str".into(),
        Value::Array(items) => {
            let mut kinds: Vec<String> = Vec::new();
            for item in items {
                let kind = shape_under(item, false);
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
            match items.len() {
                0 | 1 => format!("[{}]", kinds.join("|")),
                many => format!("[{}]*{many}", kinds.join("|")),
            }
        }
        Value::Object(members) => {
            let mut keys: Vec<&String> = members.keys().collect();
            keys.sort();
            let members: Vec<String> = keys.into_iter().map(|key| format!("{key}:{}", shape_under(&members[key], CLASSIFYING.contains(&key.as_str())))).collect();
            format!("{{{}}}", members.join(","))
        }
    }
}

/// The plan's windows in the answer `body`: each of its limits of what is spent (in tokens, `TOKENS_LIMIT`, or in its
/// credits, `CREDIT_LIMIT`, as plans bought since late 2026 count it), by its length (its unit: 5 minutes, 3 hours,
/// 1 days, 6 weeks), how much of it is used (`usage` is what it is limited to), and when it starts again. Its tools'
/// calls (`TIME_LIMIT`) are not a window of it.
fn glm_windows(body: &Value) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for item in body["data"]["limits"].as_array().into_iter().flatten() {
        if item["type"].as_str().is_some_and(|kind| !matches!(kind, "TOKENS_LIMIT" | "CREDIT_LIMIT")) {
            continue;
        }
        let by = match item["unit"].as_i64() {
            Some(5) => 1.0,
            Some(3) => 60.0,
            Some(1) => 1440.0,
            Some(6) => 10080.0,
            _ => continue,
        };
        let Some(minutes) = number(&item["number"]).map(|number| (number * by) as u32).filter(|minutes| *minutes > 0) else { continue };
        let current = number(&item["currentValue"]);
        let used = match number(&item["usage"]).filter(|limit| *limit > 0.0) {
            Some(limit) => {
                let used = match number(&item["remaining"]) {
                    Some(remaining) => (limit - remaining).max(current.unwrap_or(0.0)),
                    None => match current {
                        Some(current) => current,
                        None => continue,
                    },
                };
                used.clamp(0.0, limit) / limit * 100.0
            }
            None => match number(&item["percentage"]) {
                Some(percentage) => percentage,
                None => continue,
            },
        };
        if !windows.iter().any(|had| had.minutes == minutes) {
            windows.push(Window { minutes, used: share(used), resets: moment(&item["nextResetTime"], 2e10) });
        }
    }
    windows.sort_by_key(|window| window.minutes);
    windows
}

/// The plan's name in the answer of its subscriptions: the one of this period in force, else of this period, else
/// in force, else the first.
fn glm_plan(body: &Value) -> Option<String> {
    let rows = body["data"].as_array()?;
    let current = |row: &&Value| row["inCurrentPeriod"] == true;
    let valid = |row: &&Value| row["status"] == "VALID";
    let row = rows.iter().find(|row| current(row) && valid(row)).or_else(|| rows.iter().find(current)).or_else(|| rows.iter().find(valid)).or(rows.first())?;
    ["productName", "product_name", "planName", "plan_name"].iter().find_map(|key| row[*key].as_str()).map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
}

// MiniMax: its Token Plan's windows, else (no plan) the open platform's balance and what it spent today, on its
// platform in China (in yuan) or abroad (in dollars), whichever knows the key.

/// Which platform last knew the key (0: China's, 1: abroad), asked first.
static MINIMAX_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const MINIMAX: [(&str, &str); 2] = [("https://api.minimaxi.com", "CNY"), ("https://api.minimax.io", "USD")];

fn minimax(keys: &[String], now: u64) -> Result<Limit, Failed> {
    use std::sync::atomic::Ordering;
    let auth = bearer(&keys[0]);
    let first = MINIMAX_AT.load(Ordering::Relaxed);
    let mut failed = Failed::Unavailable;
    for at in [first, 1 - first] {
        let (base, currency) = MINIMAX[at];
        let asked = |path: &str| -> Result<Value, Failed> {
            let (status, body) = ask(&format!("{base}{path}"), &[("Authorization", &auth)], None)?;
            // (A key of the other platform's is told by a code of its own, under any status.)
            match body["base_resp"]["status_code"].as_i64() {
                Some(1004) => return Err(Failed::Key),
                Some(0) | None => {}
                Some(_) => return Err(unread(Tool::MiniMax, path, &body)),
            }
            passed(status, true).map(|()| body)
        };
        // The plan's, as it is asked now, else as it was.
        let plan = asked("/v1/token_plan/remains").map(|body| minimax_windows(&body)).and_then(|windows| match windows.is_empty() {
            true => asked("/v1/api/openplatform/coding_plan/remains").map(|body| minimax_windows(&body)),
            false => Ok(windows),
        });
        match plan {
            Ok(windows) if !windows.is_empty() => {
                MINIMAX_AT.store(at, Ordering::Relaxed);
                return Ok(limit(Tool::MiniMax, Some("Token Plan".into()), windows, None, now));
            }
            Err(Failed::Key) => {
                failed = Failed::Key;
                continue;
            }
            Err(Failed::Limited) => return Err(Failed::Limited),
            // No plan: the balance.
            _ => {}
        }
        match asked("/account/query_balance") {
            Ok(body) => {
                MINIMAX_AT.store(at, Ordering::Relaxed);
                let amount = number(&body["available_amount"]).ok_or_else(|| unread(Tool::MiniMax, "/account/query_balance", &body))?;
                let day = super::time::local_date(now);
                let date = format!("{:04}-{:02}-{:02}", day.year, day.month, day.day);
                let today = asked(&format!("/account/amount?page=1&limit=10&aggregate=true&start_date={date}&end_date={date}")).ok().and_then(|body| number(&body["consume_cash_sum"]));
                return Ok(limit(Tool::MiniMax, None, Vec::new(), Some(Balance { currency: currency.into(), amount: Some(amount), today, since: None, spent: None }), now));
            }
            Err(Failed::Key) => failed = Failed::Key,
            Err(other) => return Err(other),
        }
    }
    Err(failed)
}

/// The plan's windows in the answer `body`: of its general models (not its video's or voice's), the interval's and
/// the week's, each from how much of it is left, from when to when.
fn minimax_windows(body: &Value) -> Vec<Window> {
    let rows = body["data"]["model_remains"].as_array().or_else(|| body["model_remains"].as_array());
    let Some(row) = rows.into_iter().flatten().find(|row| row["model_name"] == "general") else { return Vec::new() };
    let window = |left: &str, start: &str, end: &str, status: &str, minutes: u32| -> Option<Window> {
        let left = number(&row[left])?;
        // (A tier not held reads as all of it left.)
        if row[status].as_i64() == Some(3) && left >= 100.0 {
            return None;
        }
        let (start, end) = (moment(&row[start], 1e12), moment(&row[end], 1e12));
        let minutes = start.zip(end).filter(|(start, end)| end > start).map_or(minutes, |(start, end)| ((end - start) / 60_000) as u32);
        Some(Window { minutes, used: share(100.0 - left), resets: end })
    };
    [
        window("current_interval_remaining_percent", "start_time", "end_time", "current_interval_status", 300),
        window("current_weekly_remaining_percent", "weekly_start_time", "weekly_end_time", "current_weekly_status", 10080),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// Volcengine Ark's Coding Plan: its windows and its plan, asked of Volcengine's OpenAPI by the account's access key,
// each request signed (HMAC-SHA256, as Volcengine signs: see `signed`).

const VOLCENGINE_HOST: &str = "open.volcengineapi.com";
const VOLCENGINE_QUERY: &str = "Action=GetCodingPlanUsage&Version=2024-01-01";

fn volcengine(keys: &[String], now: u64) -> Result<Limit, Failed> {
    let region = ["VOLCENGINE_REGION", "VOLC_REGION"].iter().find_map(|name| std::env::var(name).ok().filter(|region| !region.trim().is_empty())).unwrap_or_else(|| "cn-beijing".into());
    let signed = signed(&keys[0], &keys[1], region.trim(), now);
    let headers: Vec<(&str, &str)> = signed.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let (status, body) = ask(&format!("https://{VOLCENGINE_HOST}/?{VOLCENGINE_QUERY}"), &headers, Some(b""))?;
    passed(status, true)?;
    let (windows, plan) = volcengine_plan(&body);
    if windows.is_empty() {
        // (Its key refused, as it tells it in a body of success.)
        let code = body["ResponseMetadata"]["Error"]["Code"].as_str().unwrap_or_default();
        return Err(if ["AccessKey", "Signature", "Credential", "Unauthorized"].iter().any(|word| code.contains(word)) { Failed::Key } else { unread(Tool::Volcengine, "GetCodingPlanUsage", &body) });
    }
    Ok(limit(Tool::Volcengine, plan, windows, None, now))
}

/// The plan's windows and its name in the answer `body`: each of its quotas by its level (five hours, a week, a
/// month), how much of it is used, and when it starts again.
fn volcengine_plan(body: &Value) -> (Vec<Window>, Option<String>) {
    let result = if body["Result"].is_object() { &body["Result"] } else { &body["result"] };
    let mut windows: Vec<Window> = Vec::new();
    for quota in result["QuotaUsage"].as_array().or_else(|| result["quotaUsage"].as_array()).into_iter().flatten() {
        let level = quota["Level"].as_str().or_else(|| quota["level"].as_str()).unwrap_or_default().to_lowercase();
        let minutes = match level.as_str() {
            "session" | "5-hour" | "five_hour" | "5h" => 300,
            "weekly" | "week" => 10080,
            "monthly" | "month" => 43200,
            _ => continue,
        };
        let Some(used) = number(&quota["Percent"]).or_else(|| number(&quota["percent"])) else { continue };
        let resets = moment(&quota["ResetTimestamp"], 2e10).or_else(|| moment(&quota["resetTimestamp"], 2e10));
        if !windows.iter().any(|had| had.minutes == minutes) {
            windows.push(Window { minutes, used: share(used), resets });
        }
    }
    windows.sort_by_key(|window| window.minutes);
    let plan = ["PlanName", "PlanTier", "ProductName"].iter().find_map(|key| result[*key].as_str()).map(|name| {
        let name = name.trim_start_matches("PLAN_TIER_");
        // (Its tiers written in capitals: as a name is.)
        if name.chars().all(|c| c.is_ascii_uppercase() || c == '_') { title_case(&name.replace('_', " ")) } else { name.to_string() }
    });
    (windows, plan.filter(|name| !name.is_empty()))
}

fn title_case(words: &str) -> String {
    words
        .split(' ')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The headers of the Coding Plan's request, as asked at `now` by access key `access` (its secret `secret`) of
/// `region`: signed as Volcengine signs (its V4, HMAC-SHA256), its body empty and its host signed, not sent.
fn signed(access: &str, secret: &str, region: &str, now: u64) -> Vec<(&'static str, String)> {
    const CONTENT: &str = "application/x-www-form-urlencoded; charset=utf-8";
    let day = crate::todo::Day::from_number((now / super::DAY_MS) as i64);
    let seconds = now / 1000 % 86_400;
    let date = format!("{:04}{:02}{:02}", day.year, day.month, day.day);
    let at = format!("{date}T{:02}{:02}{:02}Z", seconds / 3600, seconds / 60 % 60, seconds % 60);
    let body = hex(&sha256(b""));
    let request = format!("POST\n/\n{VOLCENGINE_QUERY}\ncontent-type:{CONTENT}\nhost:{VOLCENGINE_HOST}\nx-content-sha256:{body}\nx-date:{at}\n\ncontent-type;host;x-content-sha256;x-date\n{body}");
    let scope = format!("{date}/{region}/ark/request");
    let to_sign = format!("HMAC-SHA256\n{at}\n{scope}\n{}", hex(&sha256(request.as_bytes())));
    let key = [region.as_bytes(), b"ark", b"request"].iter().fold(hmac(secret.as_bytes(), date.as_bytes()), |key, part| hmac(&key, part));
    let signature = hex(&hmac(&key, to_sign.as_bytes()));
    vec![
        ("Content-Type", CONTENT.into()),
        ("X-Date", at),
        ("X-Content-Sha256", body),
        ("Authorization", format!("HMAC-SHA256 Credential={access}/{scope}, SignedHeaders=content-type;host;x-content-sha256;x-date, Signature={signature}")),
    ]
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut digest = [0u8; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) };
    digest
}

fn hmac(key: &[u8], bytes: &[u8]) -> [u8; 32] {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_HMAC_SHA256_ALG_HANDLE};
    let mut digest = [0u8; 32];
    let _ = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), bytes, &mut digest) };
    digest
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Google: its plan's windows as Antigravity's own server tells them while it runs here, one limit for each group of
// models that share them (Gemini's, and the others': Claude's and GPT's), its plan as it names it ("Google AI Pro").

fn google(sign: &Sign, now: u64) -> Result<Vec<Limit>, Failed> {
    let (port, token) = sign.local.as_deref().and_then(|local| local.split_once(' ')).ok_or(Failed::Unavailable)?;
    let asked = |method: &str| -> Result<Value, Failed> {
        let url = format!("http://127.0.0.1:{port}/exa.language_server_pb.LanguageServerService/{method}");
        let headers = [("Content-Type", "application/json"), ("Accept", "application/json"), ("Connect-Protocol-Version", "1"), ("X-Codeium-Csrf-Token", token)];
        let body = br#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","locale":"en"}}"#;
        let request = crate::net::Request { method: "POST", url: &url, headers: &headers, body: Some(body), most: 4 << 20, redirects: crate::net::Redirects::Never };
        let answer = crate::net::call_here(&request).map_err(|_| Failed::Unavailable)?;
        passed(answer.status, true)?;
        Ok(serde_json::from_slice(&answer.body).unwrap_or(Value::Null))
    };
    let summary = asked("RetrieveUserQuotaSummary")?;
    let plan = asked("GetUserStatus").ok().and_then(|status| status["userStatus"]["userTier"]["name"].as_str().filter(|name| !name.is_empty()).map(str::to_string));
    let limits = google_limits(&summary, plan, now);
    if limits.is_empty() {
        return Err(unread(Tool::Google, "RetrieveUserQuotaSummary", &summary));
    }
    Ok(limits)
}

/// The limits of Antigravity's quota summary `summary`: each group's, named as it is without "models", its windows
/// each bucket's (a share left of it, where it says none, none left: what is nothing is left out of its answer).
fn google_limits(summary: &Value, plan: Option<String>, now: u64) -> Vec<Limit> {
    let groups = summary["response"]["groups"].as_array().or_else(|| summary["groups"].as_array());
    groups
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let shown = group["displayName"].as_str().unwrap_or_default().trim();
            let name = shown.strip_suffix(" Models").or_else(|| shown.strip_suffix(" models")).unwrap_or(shown).trim().to_string();
            let buckets = group["buckets"].as_array()?;
            let windows: Vec<Window> = buckets
                .iter()
                .filter_map(|bucket| {
                    let minutes = match bucket["window"].as_str()? {
                        "5h" => 300,
                        "daily" | "1d" => 1440,
                        "weekly" | "7d" => 10080,
                        _ => return None,
                    };
                    let left = number(&bucket["remainingFraction"]).unwrap_or(0.0).clamp(0.0, 1.0);
                    Some(Window { minutes, used: share((1.0 - left) * 100.0), resets: moment(&bucket["resetTime"], 1e12) })
                })
                .collect();
            if windows.is_empty() || name.is_empty() {
                return None;
            }
            // (Known by its buckets' kind, "gemini-weekly" being Gemini's, else by its name.)
            let kind = buckets.iter().find_map(|bucket| bucket["bucketId"].as_str()?.split('-').next().map(str::to_string)).unwrap_or_else(|| name.to_ascii_lowercase());
            Some(Limit { tool: Tool::Google, id: format!("google:{kind}"), name: Some(name), plan: plan.clone(), windows, balance: None, told: now })
        })
        .collect()
}

// Grok: the SuperGrok plan's credits, as Grok CLI's own service tells them to the token it is signed in with here, and
// the xAI API's prepaid balance, by a management key the user gives (its team found by the key itself).

fn grok(sign: &Sign, now: u64) -> Result<Vec<Limit>, Failed> {
    let mut limits = Vec::new();
    let mut failed = None;
    if let Some(token) = &sign.local {
        match grok_plan(token, now) {
            Ok(limit) => limits.push(limit),
            Err(why) => failed = Some(why),
        }
    }
    if let Some(key) = sign.keys.first() {
        match xai_balance(key, now) {
            Ok(limit) => limits.push(limit),
            Err(why) => failed = failed.or(Some(why)),
        }
    }
    if limits.is_empty() {
        return Err(failed.unwrap_or(Failed::Unavailable));
    }
    Ok(limits)
}

fn grok_plan(token: &str, now: u64) -> Result<Limit, Failed> {
    let authorization = bearer(token);
    let headers = [("Authorization", authorization.as_str()), ("x-xai-token-auth", "xai-grok-cli")];
    let (status, body) = ask("https://cli-chat-proxy.grok.com/v1/billing?format=credits", &headers, None)?;
    passed(status, true)?;
    // (Its plan's name asked besides: what it is said as, not needed for its credits.)
    let plan = ask("https://cli-chat-proxy.grok.com/v1/settings", &headers, None).ok().and_then(|(status, settings)| {
        (status == 200).then(|| settings["subscription_tier_display"].as_str().filter(|name| !name.is_empty()).map(str::to_string)).flatten()
    });
    grok_limit(&body, plan, now).ok_or_else(|| unread(Tool::Grok, "/v1/billing", &body))
}

/// An amount Grok's services tell in cents (`{"val": "1234"}`), in dollars.
fn cents(value: &Value) -> Option<f64> {
    number(&value["val"]).or_else(|| number(value)).map(|cents| cents / 100.0)
}

/// The SuperGrok plan's limit of Grok CLI's billing answer `body`: its credits' share used (as told, else what it
/// spent on demand of what it may) over its period, and its prepaid balance.
fn grok_limit(body: &Value, plan: Option<String>, now: u64) -> Option<Limit> {
    let config = if body["config"].is_object() { &body["config"] } else { body };
    let used = number(&config["creditUsagePercent"])
        .or_else(|| Some(cents(&config["onDemandUsed"])? / cents(&config["onDemandCap"]).filter(|cap| *cap > 0.0)? * 100.0));
    let (start, end) = match &config["currentPeriod"] {
        period if period.is_object() => (moment(&period["start"], 1e12), moment(&period["end"], 1e12)),
        _ => (moment(&config["billingPeriodStart"], 1e12), moment(&config["billingPeriodEnd"], 1e12)),
    };
    // (Its window as long as its period, in whole days: a week, or a month.)
    let minutes = match (start, end) {
        (Some(start), Some(end)) if end > start => (((end - start) as f64 / super::DAY_MS as f64).round() as u32).max(1) * 1440,
        _ => 10080,
    };
    let windows: Vec<Window> = used.into_iter().map(|used| Window { minutes, used: share(used), resets: end }).collect();
    let balance = cents(&config["prepaidBalance"]).map(|amount| Balance { currency: "USD".into(), amount: Some(amount), today: None, since: None, spent: None });
    if windows.is_empty() && balance.is_none() && end.is_none() {
        return None;
    }
    Some(Limit { tool: Tool::Grok, id: "grok".into(), name: None, plan: Some(plan.unwrap_or_else(|| "SuperGrok".into())), windows, balance, told: now })
}

fn xai_balance(key: &str, now: u64) -> Result<Limit, Failed> {
    let authorization = bearer(key);
    let headers = [("Authorization", authorization.as_str())];
    let (status, told) = ask("https://management-api.x.ai/auth/management-keys/validation", &headers, None)?;
    passed(status, true)?;
    let team = xai_team(&told).ok_or_else(|| unread(Tool::Grok, "/auth/management-keys/validation", &told))?;
    let (status, body) = ask(&format!("https://management-api.x.ai/v1/billing/teams/{team}/prepaid/balance"), &headers, None)?;
    passed(status, true)?;
    xai_limit(&body, now).ok_or_else(|| unread(Tool::Grok, "/prepaid/balance", &body))
}

/// The team a management key acts for, as checking it tells (its scope, where that is a team's, else the team it
/// was told as before).
fn xai_team(told: &Value) -> Option<String> {
    let scoped = (told["scope"].as_str() == Some("SCOPE_TEAM")).then(|| told["scopeId"].as_str()).flatten();
    scoped.or_else(|| told["teamId"].as_str()).filter(|team| !team.is_empty() && team.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map(str::to_string)
}

/// The xAI API's prepaid balance of its answer `body`: what is left, its changes' total being what was spent less what
/// was paid in.
fn xai_limit(body: &Value, now: u64) -> Option<Limit> {
    let left = -cents(&body["total"])?;
    Some(Limit { tool: Tool::Grok, id: "xai-api".into(), name: Some("API".into()), plan: None, windows: Vec::new(), balance: Some(Balance { currency: "USD".into(), amount: Some(left), today: None, since: None, spent: None }), told: now })
}

// Cursor: its plan's share used this billing cycle, as cursor.com tells the app's sign-in.

fn cursor(sign: &Sign, now: u64) -> Result<Vec<Limit>, Failed> {
    let cookie = sign.local.as_deref().and_then(super::signin::cursor_cookie).ok_or(Failed::Key)?;
    let (status, body) = ask("https://cursor.com/api/usage-summary", &[("Cookie", &cookie)], None)?;
    passed(status, true)?;
    cursor_limit(&body, now).map(|limit| vec![limit]).ok_or_else(|| unread(Tool::Cursor, "/api/usage-summary", &body))
}

/// Cursor's plan of its usage summary `body`: the share used as it tells it (in all, else the mean of its Auto's and
/// its API's, else either), else as what its plan used of its limit, else what its member's or its team's did; over its
/// billing cycle.
fn cursor_limit(body: &Value, now: u64) -> Option<Limit> {
    let individual = &body["individualUsage"];
    let plan = &individual["plan"];
    let ratio = |of: &Value| Some(number(&of["used"])? / number(&of["limit"]).filter(|limit| *limit > 0.0)? * 100.0);
    let used = number(&plan["totalPercentUsed"])
        .or_else(|| match (number(&plan["autoPercentUsed"]), number(&plan["apiPercentUsed"])) {
            (Some(auto), Some(api)) => Some((auto + api) / 2.0),
            (auto, api) => auto.or(api),
        })
        .or_else(|| ratio(plan))
        .or_else(|| ratio(&individual["overall"]))
        .or_else(|| ratio(&body["teamUsage"]["pooled"]));
    let (start, end) = (moment(&body["billingCycleStart"], 1e12), moment(&body["billingCycleEnd"], 1e12));
    let membership = body["membershipType"].as_str().filter(|kind| !kind.is_empty()).map(str::to_string);
    if used.is_none() && membership.is_none() {
        return None;
    }
    let minutes = match (start, end) {
        (Some(start), Some(end)) if end > start => (((end - start) as f64 / super::DAY_MS as f64).round() as u32).max(1) * 1440,
        _ => 43200,
    };
    let windows = used.into_iter().map(|used| Window { minutes, used: share(used), resets: end }).collect();
    Some(Limit { tool: Tool::Cursor, id: "cursor".into(), name: None, plan: membership, windows, balance: None, told: now })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The ChatGPT account this PC's Codex is signed in with, asked for its limits (by hand: it asks ChatGPT): what it
    /// answers, its windows alone printed.
    /// Antigravity's quota summary, as its server answered on the owner's PC (2026-12-02): Gemini's group and the
    /// others', each with its five hours and its week; a bucket that says nothing of what is left has none left.
    #[test]
    fn reads_antigravitys_groups_of_models() {
        let summary = json!({"response": {"groups": [
            {"displayName": "Gemini Models", "buckets": [
                {"bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 1, "resetTime": "2026-12-09T23:43:15Z"},
                {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.25, "resetTime": "2026-12-03T04:43:15Z"}]},
            {"displayName": "Claude and GPT models", "buckets": [
                {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 1},
                {"bucketId": "3p-5h", "window": "5h"}]}]}});
        let limits = google_limits(&summary, Some("Google AI Pro".into()), 7);
        assert_eq!(limits.iter().map(|limit| (limit.id.as_str(), limit.name.as_deref().unwrap())).collect::<Vec<_>>(), [("google:gemini", "Gemini"), ("google:3p", "Claude and GPT")]);
        assert_eq!(limits[0].windows.iter().map(|window| (window.minutes, window.used)).collect::<Vec<_>>(), [(10080, 0.0), (300, 75.0)]);
        assert_eq!(limits[0].windows[1].resets, crate::ai::moment("2026-12-03T04:43:15Z"));
        assert_eq!(limits[1].windows[1].used, 100.0);
        assert_eq!(limits[1].plan.as_deref(), Some("Google AI Pro"));
        assert!(google_limits(&json!({"response": {}}), None, 7).is_empty());
    }

    /// Grok CLI's credits: the share told, else the on-demand spend of its cap, over its period (a week), its prepaid
    /// balance in dollars; and the xAI API's balance, what was paid in less what was spent.
    #[test]
    fn reads_groks_credits_and_the_xai_apis_balance() {
        let body = json!({"config": {"creditUsagePercent": 42.5, "currentPeriod": {"start": "2026-12-01T00:00:00Z", "end": "2026-12-08T00:00:00Z"}, "prepaidBalance": {"val": "1250"}}});
        let limit = grok_limit(&body, Some("SuperGrok Heavy".into()), 7).unwrap();
        assert_eq!((limit.windows[0].minutes, limit.windows[0].used, limit.windows[0].resets), (10080, 42.5, crate::ai::moment("2026-12-08T00:00:00Z")));
        assert_eq!((limit.plan.as_deref(), limit.balance.as_ref().and_then(|balance| balance.amount)), (Some("SuperGrok Heavy"), Some(12.5)));
        let on_demand = json!({"config": {"onDemandUsed": {"val": "300"}, "onDemandCap": {"val": "1200"}, "billingPeriodStart": "2026-12-01T00:00:00Z", "billingPeriodEnd": "2026-12-31T00:00:00Z"}});
        let limit = grok_limit(&on_demand, None, 7).unwrap();
        assert_eq!((limit.windows[0].minutes, limit.windows[0].used, limit.plan.as_deref()), (30 * 1440, 25.0, Some("SuperGrok")));
        assert!(grok_limit(&json!({"error": "x"}), None, 7).is_none());
        assert_eq!(xai_team(&json!({"scope": "SCOPE_TEAM", "scopeId": "65c1e471-205f", "teamId": "old"})).as_deref(), Some("65c1e471-205f"));
        assert_eq!(xai_team(&json!({"teamId": "65c1"})).as_deref(), Some("65c1"));
        assert_eq!(xai_team(&json!({"teamId": "../x"})), None);
        let balance = xai_limit(&json!({"changes": [], "total": {"val": "-1000"}}), 7).unwrap();
        assert_eq!(balance.balance.unwrap().amount, Some(10.0));
    }

    /// Cursor's usage summary: the share told in all before its parts, its cycle's length, its membership as its plan.
    #[test]
    fn reads_cursors_usage_summary() {
        let body = json!({"billingCycleStart": "2026-11-15T00:00:00Z", "billingCycleEnd": "2026-12-15T00:00:00Z", "membershipType": "pro",
            "individualUsage": {"plan": {"used": 1000, "limit": 2000, "autoPercentUsed": 10.0, "apiPercentUsed": 30.0, "totalPercentUsed": 36.5}}});
        let limit = cursor_limit(&body, 7).unwrap();
        assert_eq!((limit.windows[0].minutes, limit.windows[0].used, limit.plan.as_deref()), (30 * 1440, 36.5, Some("pro")));
        let parts = json!({"individualUsage": {"plan": {"autoPercentUsed": 10.0, "apiPercentUsed": 30.0}}});
        assert_eq!(cursor_limit(&parts, 7).unwrap().windows[0].used, 20.0);
        let spent = json!({"individualUsage": {"plan": {"used": 500, "limit": 2000}}});
        assert_eq!(cursor_limit(&spent, 7).unwrap().windows[0].used, 25.0);
        assert!(cursor_limit(&json!({}), 7).is_none());
    }

    #[test]
    #[ignore]
    fn asks_this_pcs_chatgpt_account_for_its_limits() {
        let (token, account) = super::super::codex::signed_in().expect("Codex signed in with ChatGPT here");
        let limit = codex(&token, account.as_deref(), crate::station::now_ms());
        println!("{:?}", limit.as_ref().map(|limit| (&limit.plan, &limit.windows)));
        assert!(limit.is_ok());
    }

    /// The ChatGPT account's limits as `/wham/usage` answers (as Codex reads it): a Plus plan's five hours and week,
    /// each its share used and when it starts again; a Pro plan's week alone; nothing where it tells no window.
    #[test]
    fn reads_the_chatgpt_accounts_limits_as_codex_does() {
        let now = 1_795_000_000_000;
        let plus = json!({
            "plan_type": "plus",
            "rate_limit": {
                "allowed": true, "limit_reached": false,
                "primary_window": { "used_percent": 13, "limit_window_seconds": 18000, "reset_after_seconds": 13140, "reset_at": 1795013140 },
                "secondary_window": { "used_percent": 21, "limit_window_seconds": 604800, "reset_after_seconds": 84240, "reset_at": 1795084240 }
            },
            "credits": { "has_credits": false, "unlimited": false, "balance": "0" }
        });
        let limit = codex_limit(&plus, now).unwrap();
        assert_eq!((limit.tool, limit.id.as_str(), limit.plan.as_deref(), limit.told), (Tool::Codex, "codex", Some("plus"), now));
        assert_eq!(limit.windows, [Window { minutes: 300, used: 13.0, resets: Some(1_795_013_140_000) }, Window { minutes: 10080, used: 21.0, resets: Some(1_795_084_240_000) }]);
        let pro = json!({ "plan_type": "pro", "rate_limit": { "primary_window": { "used_percent": 31, "limit_window_seconds": 604800, "reset_after_seconds": 60 }, "secondary_window": null } });
        assert_eq!(codex_limit(&pro, now).unwrap().windows, [Window { minutes: 10080, used: 31.0, resets: Some(now + 60_000) }]);
        // An account with no windows: its plan, and none (what was told of its windows before no longer stands).
        let free = codex_limit(&json!({ "plan_type": "free", "rate_limit": null }), now).unwrap();
        assert_eq!((free.plan.as_deref(), free.windows.len()), (Some("free"), 0));
        let mut kept = crate::ai::Ledger::default();
        assert!(kept.read_of(Tool::Codex, 1, Ok(codex_limit(&plus, now - 60_000).unwrap()), now - 60_000));
        assert!(kept.read_of(Tool::Codex, 1, Ok(free), now));
        let shown = kept.limits().iter().find(|limit| limit.tool == Tool::Codex && limit.id == "codex").unwrap();
        assert_eq!((shown.plan.as_deref(), shown.windows.len()), (Some("free"), 0));
        // No answer of its usage at all: nothing told.
        assert!(codex_limit(&json!({ "detail": "Unauthorized" }), now).is_none());
    }

    /// The providers whose keys are set here, asked for their accounts (by hand: it asks them): each one's plan, its
    /// windows' lengths and its balance's currency, else why it was not read.
    #[test]
    #[ignore]
    fn asks_the_providers_keyed_here() {
        let now = crate::station::now_ms();
        for provider in &ALL {
            let Some(sign) = provider.sign() else { continue };
            let read = provider.read(&sign, now);
            let told = read.as_ref().map(|limits| limits.iter().map(|limit| (&limit.id, &limit.plan, limit.windows.iter().map(|window| (window.minutes, window.used)).collect::<Vec<_>>(), limit.balance.as_ref().map(|balance| &balance.currency))).collect::<Vec<_>>());
            println!("{:?}: {told:?}", provider.tool);
        }
    }

    /// Volcengine's request signed as token-monitor's test of it has it (its access key `ak`, its secret `sk`).
    #[test]
    fn signs_volcengines_request_as_volcengine_does() {
        // 2026-07-06T00:00:00Z.
        let at = crate::todo::Day { year: 2026, month: 7, day: 6 }.number() as u64 * super::super::DAY_MS;
        let headers = signed("ak", "sk", "cn-beijing", at);
        let auth = &headers.iter().find(|(name, _)| *name == "Authorization").unwrap().1;
        assert!(auth.starts_with("HMAC-SHA256 Credential=ak/20260706/cn-beijing/ark/request, "), "{auth}");
        assert!(auth.ends_with("Signature=68ffeb3bf30b0dc6b2bf535890a9dea4390245346b12a8035b940b83043cf7c0"), "{auth}");
        assert_eq!(headers.iter().find(|(name, _)| *name == "X-Date").unwrap().1, "20260706T000000Z");
    }

    /// DeepSeek's balance: the currency with the most left, else the dollar's.
    #[test]
    fn reads_deepseeks_balance() {
        let body = json!({"is_available": true, "balance_infos": [
            {"currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00"},
            {"currency": "USD", "total_balance": "5.00", "granted_balance": "0.00", "topped_up_balance": "5.00"}]});
        let balance = deepseek_balance(&body).unwrap();
        assert_eq!((balance.currency.as_str(), balance.amount), ("CNY", Some(110.0)));
        let none_left = json!({"balance_infos": [{"currency": "CNY", "total_balance": "0"}, {"currency": "USD", "total_balance": "0"}]});
        assert_eq!(deepseek_balance(&none_left).unwrap().currency, "USD");
        assert_eq!(deepseek_balance(&json!({"error": {}})), Err(Failed::Unavailable));
    }

    #[test]
    fn reads_moonshots_balance() {
        let body = json!({"code": 0, "data": {"available_balance": 49.58894, "voucher_balance": 46.58893, "cash_balance": 3.00001}, "scode": "0x0", "status": true});
        assert_eq!(moonshot_balance(&body, "CNY").unwrap().amount, Some(49.58894));
    }

    /// OpenRouter's key: its limit's share used (from what is left of it, else from what it spent in the limit's
    /// period), its plan, and what it spent today.
    #[test]
    fn reads_openrouters_key() {
        let body = json!({"data": {"usage": 12.5, "usage_daily": 0.75, "usage_weekly": 3.0, "usage_monthly": 9.0, "limit": 20, "limit_remaining": 15, "limit_reset": "weekly", "is_free_tier": false}});
        let (windows, plan, today) = openrouter_key(&body);
        assert_eq!((windows, plan, today), (vec![Window { minutes: 10080, used: 25.0, resets: None }], None, Some(0.75)));
        let body = json!({"data": {"usage": 4.0, "usage_daily": 0, "limit": 8, "limit_reset": null, "is_free_tier": true}});
        assert_eq!(openrouter_key(&body), (vec![Window { minutes: 0, used: 50.0, resets: None }], Some("Free".into()), Some(0.0)));
        assert!(openrouter_key(&json!({"data": {"usage": 4.0, "limit": null}})).0.is_empty());
    }

    /// Kimi Code's windows: the week's, the rate limit's by its length, the five hours' and the month's by their
    /// shares (0 to 1), each length once.
    #[test]
    fn reads_kimis_windows() {
        let body = json!({
            "usage": {"limit": "2048", "used": "214", "remaining": "1834", "resetTime": "2026-07-14T00:00:00Z"},
            "limits": [{"window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"}, "detail": {"limit": "200", "remaining": "50", "resetTime": "2026-07-08T05:00:00Z"}}],
            "usages": {"limit_5h": {"used_ratio": 0.9, "reset_time": "2026-07-08T05:00:00Z"}, "limit_month_total": {"used_ratio": 0.0338, "reset_time": "2026-08-01T00:00:00Z"}}});
        let windows = kimi_windows(&body);
        let shown: Vec<(u32, i32)> = windows.iter().map(|window| (window.minutes, (window.used * 100.0).round() as i32)).collect();
        assert_eq!(shown, [(300, 7500), (10080, 1045), (43200, 338)]);
        assert_eq!(windows[1].resets, super::super::moment("2026-07-14T00:00:00Z"));
        let wrapped = json!({"data": {"usages": {"limit_5h": {"used_ratio": 1.4}}}});
        assert_eq!(kimi_windows(&wrapped), [Window { minutes: 300, used: 100.0, resets: None }]);
    }

    /// GLM's windows: each limit of what is spent (tokens, or credits as plans bought now count it) by its unit and
    /// number, `usage` what it is limited to, its tools' calls not among them. Its plan, of this period's subscription
    /// in force.
    #[test]
    fn reads_glms_windows_and_plan() {
        let body = json!({"code": 200, "data": {"limits": [
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "usage": 800, "remaining": 200, "currentValue": 600, "nextResetTime": 1_780_297_200_000u64},
            {"type": "TOKENS_LIMIT", "unit": 6, "number": 1, "usage": 0, "percentage": 12},
            {"type": "TIME_LIMIT", "unit": 5, "number": 1, "usage": 100, "currentValue": 3}]}});
        assert_eq!(glm_windows(&body), [Window { minutes: 300, used: 75.0, resets: Some(1_780_297_200_000) }, Window { minutes: 10080, used: 12.0, resets: None }]);
        // (As bigmodel.cn answers a plan counted in credits, its five hours not begun.)
        let credits = json!({"code": 200, "success": true, "msg": "操作成功", "data": {"level": "lite", "limits": [
            {"type": "CREDIT_LIMIT", "unit": 3, "number": 5, "usage": 1000, "currentValue": 250, "remaining": 750, "percentage": 25},
            {"type": "CREDIT_LIMIT", "unit": 6, "number": 1, "usage": 4000, "currentValue": 0, "remaining": 4000, "percentage": 0, "nextResetTime": 1_780_297_200_000u64}]}});
        assert_eq!(glm_windows(&credits), [Window { minutes: 300, used: 25.0, resets: None }, Window { minutes: 10080, used: 0.0, resets: Some(1_780_297_200_000) }]);
        let plans = json!({"data": [{"productName": "GLM Coding Lite", "status": "EXPIRED", "inCurrentPeriod": false}, {"productName": "GLM Coding Pro", "status": "VALID", "inCurrentPeriod": true}]});
        assert_eq!(glm_plan(&plans).as_deref(), Some("GLM Coding Pro"));
    }

    /// GLM's account asked of both its platforms (a key of bigmodel.cn's is known to Z.ai's, and the other way about):
    /// its plan's, of the first holding one, one's "no Coding Plan" not taken as GLM not reached (#39); neither holding
    /// one, the balance the first that knew the key tells, with no plan and no windows; an answer of neither kind not
    /// read; the other platform not reached after one held none, not reached (its plan may be there).
    #[test]
    fn asks_glms_other_platform_where_one_holds_no_plan() {
        // Each platform's answers, of its quota, its subscriptions and its balance.
        type Answers = [Result<Value, Failed>; 3];
        let no_plan = || Ok(json!({"code": 500, "msg": "当前用户不存在coding plan", "success": false}));
        let none = || Ok(json!({"code": 200, "data": [], "success": true}));
        let balance = |amount: f64| Ok(json!({"code": 200, "data": {"availableBalance": amount}, "success": true}));
        let quota = || Ok(json!({"code": 200, "success": true, "data": {"limits": [{"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 40}]}}));
        let pro = || Ok(json!({"code": 200, "success": true, "data": [{"productName": "GLM Coding Pro", "status": "VALID", "inCurrentPeriod": true}]}));
        let unasked = || [Err(Failed::Limited), Err(Failed::Limited), Err(Failed::Limited)];
        let read = |cn: Answers, abroad: Answers, first: usize| {
            let asked = |at: usize, path: &str| {
                let of = [GLM_QUOTA, GLM_SUBSCRIPTIONS, GLM_BALANCE].iter().position(|asked| *asked == path).expect("one of GLM's");
                [&cn, &abroad][at][of].clone()
            };
            glm_read(asked, first, 7)
        };
        let told = |read: &(Result<Limit, Failed>, Option<usize>)| {
            let limit = read.0.as_ref().expect("read");
            (limit.plan.clone(), limit.windows.len(), limit.balance.as_ref().map(|balance| (balance.currency.clone(), balance.amount)), read.1)
        };
        // Its plan on Z.ai's, bigmodel.cn's holding none.
        let read_of = read([no_plan(), none(), balance(3.0)], [quota(), pro(), balance(2.0)], 0);
        assert_eq!(told(&read_of), (Some("GLM Coding Pro".into()), 1, Some(("USD".into(), Some(2.0))), Some(1)));
        // On the first asked: the other not asked.
        let read_of = read([quota(), pro(), balance(3.0)], unasked(), 0);
        assert_eq!(told(&read_of), (Some("GLM Coding Pro".into()), 1, Some(("CNY".into(), Some(3.0))), Some(0)));
        // Neither holding one: the first's balance, no plan.
        let read_of = read([no_plan(), none(), balance(3.0)], [no_plan(), none(), balance(2.0)], 0);
        assert_eq!(told(&read_of), (None, 0, Some(("CNY".into(), Some(3.0))), Some(0)));
        let read_of = read([no_plan(), none(), balance(3.0)], [no_plan(), none(), balance(2.0)], 1);
        assert_eq!(told(&read_of), (None, 0, Some(("USD".into(), Some(2.0))), Some(1)));
        // The other refusing the key: the first's.
        let read_of = read([no_plan(), none(), balance(3.0)], [Err(Failed::Key), Err(Failed::Key), Err(Failed::Key)], 0);
        assert_eq!(told(&read_of), (None, 0, Some(("CNY".into(), Some(3.0))), Some(0)));
        // Its balance not told: no plan still.
        let read_of = read([no_plan(), none(), Err(Failed::Unavailable)], [no_plan(), none(), Err(Failed::Unavailable)], 0);
        assert_eq!(told(&read_of), (None, 0, None, Some(0)));
        // The other not reached: not reached.
        assert_eq!(read([no_plan(), none(), balance(3.0)], [Err(Failed::Unavailable), Err(Failed::Unavailable), Err(Failed::Unavailable)], 0), (Err(Failed::Unavailable), None));
        // Both refusing the key: refused.
        let refused = || [Err(Failed::Key), Err(Failed::Key), Err(Failed::Key)];
        assert_eq!(read(refused(), refused(), 0), (Err(Failed::Key), None));
        // Its quota told in a form not read, or refused with a subscription in force: not read.
        let other = || Ok(json!({"code": 200, "success": true, "data": {"limits": [{"type": "TOKENS_LIMIT", "unit": 9, "number": 1, "percentage": 40}]}}));
        assert_eq!(read([other(), pro(), balance(3.0)], unasked(), 0), (Err(Failed::Unavailable), None));
        assert_eq!(read([no_plan(), pro(), balance(3.0)], unasked(), 0), (Err(Failed::Unavailable), None));
        // Its subscriptions not told (a failed answer with no rows, rows with no status): not read, not "no plan" (a
        // review: a plan held there would have been said not to be).
        let failed = || Ok(json!({"code": 500, "success": false, "data": []}));
        let statusless = || Ok(json!({"code": 200, "success": true, "data": [{"productName": "GLM Coding Pro"}]}));
        for subscriptions in [failed(), statusless(), Ok(json!({"code": 200, "data": []}))] {
            assert_eq!(read([no_plan(), subscriptions, balance(3.0)], [no_plan(), none(), balance(2.0)], 0), (Err(Failed::Unavailable), None));
        }
    }

    /// An answer not read is noted by its shape: its keys (in order) and the kinds of their values, the values only of
    /// what tells what kind of answer it is (its code, a limit's type and unit …), never of what tells of the account;
    /// an array's elements each kind once, with how many there were.
    #[test]
    fn notes_an_answer_not_read_by_its_shape() {
        let body = json!({"success": false, "code": 500, "msg": "当前用户不存在coding plan", "data": {"limits": [
            {"type": "TIME_LIMIT", "unit": 7, "usage": 100, "email": "someone@example.com"},
            {"type": "TIME_LIMIT", "unit": 7, "usage": 3, "email": "other@example.com"},
            {"type": "TOKENS_LIMIT", "unit": 7, "usage": 3, "email": null}], "plan": [], "user": "someone"}});
        assert_eq!(
            shape(&body),
            r#"{code:500,data:{limits:[{email:str,type:"TIME_LIMIT",unit:7,usage:num}|{email:null,type:"TOKENS_LIMIT",unit:7,usage:num}]*3,plan:[],user:str},msg:str,success:false}"#
        );
    }

    /// MiniMax's windows: its general models' interval and week, from how much is left, the interval's length from
    /// when to when; a tier not held left out; its video's not read.
    #[test]
    fn reads_minimaxs_windows() {
        let body = json!({"base_resp": {"status_code": 0}, "data": {"model_remains": [
            {"model_name": "video", "current_interval_remaining_percent": "10"},
            {"model_name": "general", "current_interval_remaining_percent": "96", "start_time": 1_780_279_200_000u64, "end_time": 1_780_297_200_000u64,
             "current_weekly_remaining_percent": "100", "current_weekly_status": 3, "weekly_start_time": 1_780_243_200_000u64, "weekly_end_time": 1_780_848_000_000u64}]}});
        assert_eq!(minimax_windows(&body), [Window { minutes: 300, used: 4.0, resets: Some(1_780_297_200_000) }]);
        assert!(minimax_windows(&json!({"data": {}})).is_empty());
    }

    /// Volcengine's plan: each quota by its level, its reset in seconds; its tier as a name.
    #[test]
    fn reads_volcengines_plan() {
        let body = json!({"ResponseMetadata": {}, "Result": {"Status": "ACTIVE", "PlanTier": "PLAN_TIER_PRO", "QuotaUsage": [
            {"Level": "weekly", "Percent": 41.5, "ResetTimestamp": 1_780_848_000},
            {"Level": "session", "Percent": 3, "ResetTimestamp": 1_780_297_200},
            {"Level": "daily", "Percent": 9}]}});
        let (windows, plan) = volcengine_plan(&body);
        assert_eq!(windows, [Window { minutes: 300, used: 3.0, resets: Some(1_780_297_200_000) }, Window { minutes: 10080, used: 41.5, resets: Some(1_780_848_000_000) }]);
        assert_eq!(plan.as_deref(), Some("Pro"));
    }
}
