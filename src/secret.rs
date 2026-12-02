//! What Glance keeps for this Windows user alone: protected with DPAPI (the user's own key, and an entropy of the
//! kind of thing kept, which a program of the user's that reads it must know), written as hex. An AI provider's key, a
//! calendar's address that holds its own key.

use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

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
    let given = CRYPT_INTEGER_BLOB { cbData: protected.len() as u32, pbData: protected.as_ptr() as *mut u8 };
    let entropy = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptUnprotectData(&given, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
    Some(taken(out))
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
}
