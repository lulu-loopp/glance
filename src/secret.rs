//! What Glance keeps for this Windows user alone: protected with DPAPI (the user's own key, and an entropy of the
//! kind of thing kept, which a program of the user's that reads it must know), written as hex. An AI provider's key, a
//! calendar's address that holds its own key. And what another program of the user's sealed with Electron's safe
//! storage (see `electron_unsealed`).

use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    BCryptDecrypt, BCryptDestroyKey, BCryptGenerateSymmetricKey, CryptProtectData, CryptUnprotectData, BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_FLAGS,
    BCRYPT_KEY_HANDLE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// `plain` protected for this Windows user, with `entropy`.
pub fn protect(plain: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    let given = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
    let entropy = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptProtectData(&given, windows::core::PCWSTR::null(), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
    Some(taken(out))
}

/// What `protected` was, where it was protected for this Windows user with `entropy`.
pub fn unprotect(protected: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    unprotect_with(protected, Some(entropy))
}

/// What `protected` was, protected for this Windows user with `entropy` or with none (as other programs protect theirs).
fn unprotect_with(protected: &[u8], entropy: Option<&[u8]>) -> Option<Vec<u8>> {
    let given = CRYPT_INTEGER_BLOB { cbData: protected.len() as u32, pbData: protected.as_ptr() as *mut u8 };
    let entropy = entropy.map(|entropy| CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 });
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptUnprotectData(&given, None, entropy.as_ref().map(|entropy| entropy as *const _), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
    Some(taken(out))
}

// Electron's safe storage on Windows (Chromium's `os_crypt`): a key of 32 bytes kept in the program's `Local State`
// (its `os_crypt.encrypted_key`, base64 of `DPAPI` and the key protected for the user with no entropy), and each
// thing sealed with it as `v10`, a nonce of 12 bytes, and the thing in AES-256-GCM with its tag of 16 after it.

/// What a program keeping its data in `user_data` (where its `Local State` is) sealed as `sealed` with Electron's safe
/// storage; none where it was not, or not by this Windows user.
pub fn electron_unsealed(user_data: &std::path::Path, sealed: &[u8]) -> Option<Vec<u8>> {
    let state: serde_json::Value = serde_json::from_slice(&std::fs::read(user_data.join("Local State")).ok()?).ok()?;
    let wrapped = crate::lyrics::base64_decoded(state["os_crypt"]["encrypted_key"].as_str()?)?;
    let key = unprotect_with(wrapped.strip_prefix(b"DPAPI")?, None)?;
    opened_v10(&key, sealed)
}

/// `sealed` (as `v10` and the rest: see above) opened with `key`; none where its tag is not right for it.
fn opened_v10(key: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let rest = sealed.strip_prefix(b"v10")?;
    (rest.len() >= NONCE + TAG).then_some(())?;
    let (nonce, rest) = rest.split_at(NONCE);
    let (cipher, tag) = rest.split_at(rest.len() - TAG);
    aes_gcm_opened(key, nonce, cipher, tag)
}

const NONCE: usize = 12;
const TAG: usize = 16;

/// `cipher` opened with AES-GCM (`key` 16, 24 or 32 bytes), its `tag` checked; none where it is not right.
fn aes_gcm_opened(key: &[u8], nonce: &[u8], cipher: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    let mut handle = BCRYPT_KEY_HANDLE::default();
    unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut handle, None, key, 0) }.ok().ok()?;
    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr() as *mut u8,
        cbNonce: nonce.len() as u32,
        pbTag: tag.as_ptr() as *mut u8,
        cbTag: tag.len() as u32,
        ..Default::default()
    };
    let mut plain = vec![0u8; cipher.len()];
    let mut length = 0u32;
    let opened = unsafe { BCryptDecrypt(handle, Some(cipher), Some(&mut info as *mut _ as *const core::ffi::c_void), None, Some(&mut plain), &mut length, BCRYPT_FLAGS(0)) };
    let _ = unsafe { BCryptDestroyKey(handle) };
    opened.ok().ok()?;
    plain.truncate(length as usize);
    Some(plain)
}

/// `text` protected (see `protect`), as hex.
pub fn protect_text(text: &str, entropy: &[u8]) -> Option<String> {
    protect(text.as_bytes(), entropy).map(|bytes| hex(&bytes))
}

/// What `protected` (as `protect_text` wrote it) was.
pub fn unprotect_text(protected: &str, entropy: &[u8]) -> Option<String> {
    unprotect(&hex_bytes(protected)?, entropy).and_then(|bytes| String::from_utf8(bytes).ok())
}

/// The bytes of `blob` (as DPAPI gives them), its memory let go of.
fn taken(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let bytes = unsafe { std::slice::from_raw_parts(blob.pbData, blob.cbData as usize) }.to_vec();
    unsafe { LocalFree(Some(HLOCAL(blob.pbData.cast()))) };
    bytes
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    text.len().is_multiple_of(2).then_some(())?;
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text protected reads back as it was with its entropy, and with no other. What is not protected reads as none.
    #[test]
    fn text_protected_reads_back_with_its_entropy_only() {
        let protected = protect_text("https://a.b/c.ics?token=1", b"one").unwrap();
        assert!(!protected.contains("token") && !protected.contains(&hex(b"token")));
        assert_eq!(unprotect_text(&protected, b"one").as_deref(), Some("https://a.b/c.ics?token=1"));
        assert_eq!(unprotect_text(&protected, b"two"), None);
        assert!(unprotect(b"not protected", b"one").is_none() && hex_bytes("abc").is_none());
    }

    /// AES-256-GCM opens as the standard's own case has it (McGrew and Viega's test case 14: key and nonce all zero),
    /// and not with its tag or what it hides changed.
    #[test]
    fn sealed_as_electron_seals_opens_with_its_key_only() {
        let (key, cipher, tag) = ([0u8; 32], hex_bytes("cea7403d4d606b6e074ec5d3baf39d18").unwrap(), hex_bytes("d0d1c8a799996bf0265b98b5d48ab919").unwrap());
        let sealed = [b"v10".as_slice(), &[0u8; NONCE], &cipher, &tag].concat();
        assert_eq!(opened_v10(&key, &sealed), Some(vec![0u8; 16]));
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(opened_v10(&key, &changed), None);
        changed = sealed.clone();
        changed[3 + NONCE] ^= 1;
        assert_eq!(opened_v10(&key, &changed), None);
        assert_eq!(opened_v10(&[1u8; 32], &sealed), None);
        assert_eq!(opened_v10(&key, &sealed[3..]), None);
        assert_eq!(opened_v10(&key, b"v10short"), None);
    }

    /// A program's key in its `Local State`, protected for the user with no entropy as Chromium protects it, opens
    /// what it sealed.
    #[test]
    fn what_a_program_sealed_opens_with_the_key_in_its_local_state() {
        let folder = std::env::temp_dir().join(format!("glance-sealed-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let given = CRYPT_INTEGER_BLOB { cbData: 32, pbData: [0u8; 32].as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe { CryptProtectData(&given, windows::core::PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.unwrap();
        let wrapped = [b"DPAPI".as_slice(), &taken(out)].concat();
        std::fs::write(folder.join("Local State"), serde_json::json!({ "os_crypt": { "encrypted_key": crate::diagnostics::base64(&wrapped) } }).to_string()).unwrap();
        let sealed = [b"v10".as_slice(), &[0u8; NONCE], &hex_bytes("cea7403d4d606b6e074ec5d3baf39d18").unwrap(), &hex_bytes("d0d1c8a799996bf0265b98b5d48ab919").unwrap()].concat();
        assert_eq!(electron_unsealed(&folder, &sealed), Some(vec![0u8; 16]));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
