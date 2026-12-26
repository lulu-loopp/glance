//! The p2p crate as the phone app calls it (`dev.weiyi.glance.remote.Across`): a paired PC not reached at its addresses
//! is knocked at through the introducer and a tunnel made to it, carrying the nearby channel and the phone channel, the
//! app's requests then asked at ports on `127.0.0.1`. The app's certificate is presented, signed for by its key in the
//! system's key store (the key never leaves it): Rust asks the app to sign.

use std::sync::{Arc, OnceLock};

use glance_p2p::meet::{self, Knocked, Room, INTRODUCER};
use glance_p2p::tunnel::{Identity, Key};
use glance_p2p::way::Ways;
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::jstring;
use jni::{JNIEnv, JavaVM};

/// The services each tunnel carries, in the order their ports are told: the nearby channel, the phone channel.
const SERVICES: [u8; 2] = [1, 2];

/// The tunnels made, as this phone (made as the first is asked for: the certificate is the app's for good).
static WAYS: OnceLock<Ways> = OnceLock::new();

extern "C" {
    fn __android_log_write(priority: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

/// What happened, to the system's log (as the app's own notes go there).
fn note(said: String) {
    let text = std::ffi::CString::new(said.replace('\0', " ")).unwrap_or_default();
    // (4: info.)
    unsafe { __android_log_write(4, c"glance-p2p".as_ptr(), text.as_ptr()) };
}

/// The phone presenting `certificate`, its key asked to sign through `signs` (the app's `Signs`), as Rust's threads ask.
fn identity(env: &mut JNIEnv, certificate: &JByteArray, signs: &JObject) -> jni::errors::Result<Identity> {
    let certificate = env.convert_byte_array(certificate)?;
    let vm: Arc<JavaVM> = Arc::new(env.get_java_vm()?);
    let signs: GlobalRef = env.new_global_ref(signs)?;
    let sign = move |message: &[u8]| -> Option<Vec<u8>> {
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let signed = (|| {
            let message = env.byte_array_from_slice(message)?;
            let signed = env.call_method(&signs, "sign", "([B)[B", &[JValue::Object(&message)])?.l()?;
            if signed.is_null() {
                return Ok(None);
            }
            env.convert_byte_array(JByteArray::from(signed)).map(Some)
        })();
        // (What the key store threw is not left pending on this thread.)
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        signed.ok().flatten()
    };
    Ok(Identity { certificate, key: Key::Held(Arc::new(sign)) })
}

fn text(env: &mut JNIEnv, said: &JString) -> String {
    env.get_string(said).map(String::from).unwrap_or_default()
}

fn answer(env: &mut JNIEnv, said: serde_json::Value) -> jstring {
    env.new_string(said.to_string()).map(|made| made.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// `Across.reach(room, key, pin, certificate, signs)`: the PC whose room is `room` (its key `key`), presenting the
/// certificate of fingerprint `pin`, reached across networks as this phone (`certificate`, signed for by `signs`).
/// Blocks. Answers `{"ports": [nearby, phone]}` (on `127.0.0.1`), or `{"why": "offline" | "absent" | "refused" |
/// "blocked"}`.
#[no_mangle]
pub extern "system" fn Java_dev_weiyi_glance_remote_Across_reach<'local>(mut env: JNIEnv<'local>, _: JClass<'local>, room: JString<'local>, key: JString<'local>, pin: JString<'local>, certificate: JByteArray<'local>, signs: JObject<'local>) -> jstring {
    let room = Room { room: text(&mut env, &room), key: text(&mut env, &key) };
    let pin = text(&mut env, &pin);
    if WAYS.get().is_none() {
        match identity(&mut env, &certificate, &signs) {
            Ok(me) => {
                let _ = WAYS.set(Ways::new(INTRODUCER, me, &SERVICES, note));
            }
            Err(error) => return answer(&mut env, serde_json::json!({ "why": "offline", "error": error.to_string() })),
        }
    }
    let ways = WAYS.get().expect("made above");
    let said = match ways.reach(&pin, &[room]) {
        Ok(ports) => serde_json::json!({ "ports": ports }),
        Err(why) => serde_json::json!({ "why": why.said() }),
    };
    answer(&mut env, said)
}

/// `Across.introduce(paired, me)`: where the PC paired by `paired` (its key, as hex) is met across networks, asked at the
/// room it keeps for this phone, whose certificate is that of fingerprint `me`. Blocks. Answers `{"room", "key",
/// "fingerprint"}`, or `{"why": "offline" | "absent" | "refused"}`.
#[no_mangle]
pub extern "system" fn Java_dev_weiyi_glance_remote_Across_introduce<'local>(mut env: JNIEnv<'local>, _: JClass<'local>, paired: JString<'local>, me: JString<'local>) -> jstring {
    let (paired, me) = (text(&mut env, &paired), text(&mut env, &me));
    let Some(key) = meet::unhex(&paired).and_then(|key| <[u8; 32]>::try_from(key).ok()) else { return answer(&mut env, serde_json::json!({ "why": "refused" })) };
    let said = match meet::introduce(INTRODUCER, &key, &me) {
        Ok(told) => serde_json::json!(told),
        Err(not) => {
            note(format!("not introduced ({not:?})"));
            let why = match not {
                Knocked::Unreached(_) => "offline",
                Knocked::Answered(_) => "refused",
                Knocked::Absent | Knocked::NotAnswered | Knocked::Unreadable => "absent",
            };
            serde_json::json!({ "why": why })
        }
    };
    answer(&mut env, said)
}

/// `Across.wayTo(pin)`: the ports the PC of `pin` is asked at through a tunnel made to it (as `reach` answers them),
/// where one is open, else `{}`.
#[no_mangle]
pub extern "system" fn Java_dev_weiyi_glance_remote_Across_wayTo<'local>(mut env: JNIEnv<'local>, _: JClass<'local>, pin: JString<'local>) -> jstring {
    let pin = text(&mut env, &pin);
    let said = WAYS.get().and_then(|ways| ways.way_to(&pin)).map_or(serde_json::json!({}), |ports| serde_json::json!({ "ports": ports }));
    answer(&mut env, said)
}

/// `Across.letGo(pin)`: the tunnel made to the PC of `pin` closed (it is reached at an address again, or no longer
/// paired).
#[no_mangle]
pub extern "system" fn Java_dev_weiyi_glance_remote_Across_letGo<'local>(mut env: JNIEnv<'local>, _: JClass<'local>, pin: JString<'local>) {
    let pin = text(&mut env, &pin);
    if let Some(ways) = WAYS.get() {
        ways.let_go(&pin);
    }
}
