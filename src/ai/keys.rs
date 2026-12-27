//! The keys of the user's AI providers' accounts: each one taken from the environment variable its provider's own
//! tools read (as `DEEPSEEK_API_KEY`) where that is set, else as the user gave it on the AI component's page, kept in
//! Glance's local folder protected for this Windows user alone (DPAPI), never in the settings. A key is only ever sent
//! to its own provider, and never shown or written down as it is.

use std::collections::BTreeMap;
use std::path::Path;

use crate::secret;

/// The file the keys given are kept in (in the local folder): each provider's, protected, as hex.
const FILE: &str = "ai-keys.json";
/// What the keys are protected with besides the user's own: a program of the user's that reads them must know it.
const ENTROPY: &[u8] = b"Glance AI provider key";

/// Where a provider's key is taken from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kept {
    /// The environment variable of that name.
    Env(&'static str),
    /// As the user gave it.
    Given,
    None,
}

/// Where the key of provider `id` (whose tools read it from the variables `env`) is taken from: the one given here,
/// where one is (given in Glance, it is what is meant), else the first of `env` set.
pub fn kept(id: &str, env: &[&'static str]) -> Kept {
    kept_in(&crate::settings::local_dir(), id, env)
}

fn kept_in(dir: &Path, id: &str, env: &[&'static str]) -> Kept {
    if read(dir).is_ok_and(|keys| keys.contains_key(id)) {
        return Kept::Given;
    }
    env.iter().find(|name| from_env(name).is_some()).map_or(Kept::None, |name| Kept::Env(name))
}

/// Whether those given can be read now (or none are): none is taken for taken away till then.
pub fn readable() -> bool {
    read(&crate::settings::local_dir()).is_ok()
}

/// The key of provider `id`, as given, else from the first of `env` set (none where neither is: see `kept`).
pub fn key(id: &str, env: &[&'static str]) -> Option<String> {
    key_in(&crate::settings::local_dir(), id, env)
}

fn key_in(dir: &Path, id: &str, env: &[&'static str]) -> Option<String> {
    match read(dir).unwrap_or_default().get(id) {
        Some(given) => secret::unprotect_text(given, ENTROPY),
        None => env.iter().find_map(|name| from_env(name)),
    }
}

/// The variable `name`, where it is set to something (spaces round it taken away).
fn from_env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

/// Keeps `key` as the one given for provider `id` (spaces round it taken away); an empty one is none.
pub fn give(id: &str, key: &str) -> std::io::Result<()> {
    give_in(&crate::settings::local_dir(), id, key)
}

fn give_in(dir: &Path, id: &str, key: &str) -> std::io::Result<()> {
    let mut keys = read(dir)?;
    match key.trim() {
        "" => keys.remove(id),
        key => keys.insert(id.to_string(), secret::protect_text(key, ENTROPY).ok_or_else(std::io::Error::last_os_error)?),
    };
    std::fs::create_dir_all(dir)?;
    super::write_whole(dir, FILE, &serde_json::to_vec_pretty(&keys).unwrap_or_default())
}

/// The keys given, by provider, protected. An error where they are there and cannot be read now (see `crate::kept`):
/// one more is not kept then, as the others would be lost with it.
fn read(dir: &Path) -> std::io::Result<BTreeMap<String, String>> {
    Ok(crate::kept::json(&dir.join(FILE))?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key given is kept protected (not as it was given) and read back as it was; given empty, it is none; a
    /// variable set is taken where none is given, and the one given before it.
    #[test]
    fn keeps_a_key_given_protected_and_before_the_variable() {
        let dir = crate::settings::local_dir().join("keys");
        let made_up = "sk-made-up-0123456789";
        give_in(&dir, "deepseek", &format!(" {made_up} ")).unwrap();
        let file = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!file.contains(made_up) && !file.contains(&secret::hex(made_up.as_bytes())));
        assert_eq!(key_in(&dir, "deepseek", &[]).as_deref(), Some(made_up));
        assert_eq!((kept_in(&dir, "deepseek", &[]), kept_in(&dir, "kimi", &[])), (Kept::Given, Kept::None));
        // (A variable only this test sets.)
        const VARIABLE: &str = "GLANCE_TEST_AI_KEY_VARIABLE";
        unsafe { std::env::set_var(VARIABLE, "sk-from-the-variable") };
        assert_eq!(key_in(&dir, "deepseek", &[VARIABLE]).as_deref(), Some(made_up));
        assert_eq!(kept_in(&dir, "deepseek", &[VARIABLE]), Kept::Given);
        give_in(&dir, "deepseek", "  ").unwrap();
        assert_eq!(key_in(&dir, "deepseek", &[VARIABLE]).as_deref(), Some("sk-from-the-variable"));
        assert_eq!(kept_in(&dir, "deepseek", &[VARIABLE]), Kept::Env(VARIABLE));
        unsafe { std::env::remove_var(VARIABLE) };
        assert_eq!((key_in(&dir, "deepseek", &[]), kept_in(&dir, "deepseek", &[])), (None, Kept::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key given while those before cannot be read (another program holds the file) is refused, and they stay.
    #[test]
    fn a_key_given_never_loses_the_others() {
        let dir = crate::settings::local_dir().join("keys-held");
        give_in(&dir, "deepseek", "sk-one").unwrap();
        // (Not to be read, and to be replaced all the same, as when that program lets go of it in between.)
        let reading = |how: &[&str]| assert!(std::process::Command::new("icacls").arg(dir.join(FILE)).args(how).output().unwrap().status.success());
        reading(&["/deny", "*S-1-1-0:(RD)"]);
        assert!(std::fs::read(dir.join(FILE)).is_err());
        assert!(give_in(&dir, "kimi", "sk-two").is_err());
        reading(&["/remove:d", "*S-1-1-0"]);
        assert_eq!(key_in(&dir, "deepseek", &[]).as_deref(), Some("sk-one"));
        give_in(&dir, "kimi", "sk-two").unwrap();
        assert_eq!(key_in(&dir, "deepseek", &[]).as_deref(), Some("sk-one"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
