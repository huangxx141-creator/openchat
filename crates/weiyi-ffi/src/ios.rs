//! iOS C ABI bridge.
//!
//! The Keychain wrapper owns key retrieval and supplies one transient 32-byte
//! database key to this module.  The key is copied into a zeroizing buffer and
//! never crosses into the mobile view or is serialized into an event.

use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::slice;
use zeroize::Zeroizing;

fn open_impl(
    path: *const c_char,
    key: *const u8,
    key_len: usize,
) -> Option<*mut WeiYiClientHandle> {
    if path.is_null() || key.is_null() || key_len != 32 {
        return None;
    }
    let path = unsafe { CStr::from_ptr(path) }.to_str().ok()?;
    if path.is_empty() {
        return None;
    }

    let mut bytes = Zeroizing::new([0u8; 32]);
    unsafe { ptr::copy_nonoverlapping(key, bytes.as_mut_ptr(), bytes.len()) };
    let db_key = SqlCipherKey::from_bytes(*bytes);
    let provider = StaticMasterKeyProvider::new(db_key, KeystoreSecurityLevel::Software);
    let client = WeiYiClient::open(WeiYiClientConfig::new(path, false), &provider).ok()?;
    let client = std::sync::Arc::new(Mutex::new(client));
    let io = mobile_io::MobileIo::new(client.clone()).ok()?;
    Some(Box::into_raw(Box::new(WeiYiClientHandle {
        client,
        io,
        screen: Mutex::new(mobile::State::default()),
    })))
}

/// Open the SQLCipher database with a key supplied by the native Keychain
/// layer.  The key must be exactly 32 bytes and is never returned to the UI.
#[unsafe(no_mangle)]
pub extern "C" fn openchat_ios_open(
    path: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut WeiYiClientHandle {
    catch_unwind(AssertUnwindSafe(|| open_impl(path, key, key_len)))
        .ok()
        .flatten()
        .unwrap_or(ptr::null_mut())
}

/// Apply one JSON mobile event and return a display-only JSON view.
#[unsafe(no_mangle)]
pub extern "C" fn openchat_ios_step(
    handle: *mut WeiYiClientHandle,
    event: *const c_char,
) -> *mut c_char {
    let response = catch_unwind(AssertUnwindSafe(|| -> Option<Value> {
        let h = unsafe { handle.as_ref() }?;
        if event.is_null() {
            return None;
        }
        let raw = unsafe { CStr::from_ptr(event) }.to_str().ok()?;
        let event: Value = serde_json::from_str(raw).ok()?;
        let mut state = h.screen.lock().ok()?;
        let mut client = h.client.lock().ok()?;
        if event["action"] == "background" {
            client.interrupt_io();
        }
        let mut view = state.step(
            &mut mobile_io::ViewBackend {
                client: &mut client,
                io: &h.io,
            },
            &event,
        );
        if event["action"] != "background" {
            for e in client.poll_events(512) {
                match e {
                    weiyi_core::CoreEvent::MessageReceived { .. } => view["notify"] = json!(true),
                    weiyi_core::CoreEvent::IdentityFingerprintChanged { .. } => {
                        state.notice =
                            "联系人安全指纹已变更，已暂停向其发送消息。请在联系人页核对。".into();
                        if view["auth"] != true {
                            view["notice"] = json!(state.notice);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(view)
    }))
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        json!({
            "route":"messages",
            "title":"OpenChat",
            "notice":"无法读取客户端状态，请重新打开应用",
            "items":[]
        })
    });
    to_c_string_ptr(response.to_string())
}

/// Close the client and release its SQLCipher connection and worker.
#[unsafe(no_mangle)]
pub extern "C" fn openchat_ios_close(handle: *mut WeiYiClientHandle) {
    super::weiyi_core_shutdown(handle);
}

/// Return compact QR modules as `{width,modules_b64}` JSON.
#[unsafe(no_mangle)]
pub extern "C" fn openchat_ios_qr_modules(code: *const c_char) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| -> Option<String> {
        if code.is_null() {
            return None;
        }
        let code = unsafe { CStr::from_ptr(code) }.to_str().ok()?;
        let modules = mobile::qr::modules(code)?;
        let width = modules.len().isqrt();
        (width > 0 && width.checked_mul(width) == Some(modules.len())).then(|| {
            json!({
                "width": width,
                "modules_b64": STANDARD.encode(modules),
            })
            .to_string()
        })
    }))
    .ok()
    .flatten();
    result.map(to_c_string_ptr).unwrap_or(ptr::null_mut())
}

/// Decode an 8-bit luminance QR frame into the signed invite code.
#[unsafe(no_mangle)]
pub extern "C" fn openchat_ios_qr_read(y: *const u8, width: usize, height: usize) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| -> Option<String> {
        // Reject dimensions before constructing the raw slice. The length is
        // supplied by the caller, so this is the C-ABI boundary's only safe
        // upper bound before `from_raw_parts`.
        if y.is_null() || width == 0 || height == 0 || width > 2048 || height > 2048 {
            return None;
        }
        let len = width.checked_mul(height)?;
        let frame = unsafe { slice::from_raw_parts(y, len) };
        mobile::qr::read(width, height, frame)
    }))
    .ok()
    .flatten();
    result.map(to_c_string_ptr).unwrap_or(ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn take(ptr: *mut c_char) -> String {
        assert!(!ptr.is_null());
        let out = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
        weiyi_core_free_string(ptr);
        out
    }

    #[test]
    fn ios_bridge_persists_identity_without_exposing_key() {
        let dir = tempdir().unwrap();
        let path = CString::new(dir.path().join("ios.db").to_string_lossy().as_bytes()).unwrap();
        let key = [0x5au8; 32];
        let handle = openchat_ios_open(path.as_ptr(), key.as_ptr(), key.len());
        assert!(!handle.is_null());
        let start = CString::new(r#"{"action":"start"}"#).unwrap();
        let view = take(openchat_ios_step(handle, start.as_ptr()));
        assert!(view.contains("onboarding"));
        let create =
            CString::new(r#"{"cmd":"create_identity","args":{"display_name":"iOS"}}"#).unwrap();
        let created = take(weiyi_core_dispatch_json(handle, create.as_ptr()));
        assert!(created.contains("iOS"));
        assert!(!created.contains("db_key"));
        openchat_ios_close(handle);

        let handle = openchat_ios_open(path.as_ptr(), key.as_ptr(), key.len());
        assert!(!handle.is_null());
        let get = CString::new(r#"{"cmd":"get_identity","args":{}}"#).unwrap();
        let identity = take(weiyi_core_dispatch_json(handle, get.as_ptr()));
        assert!(identity.contains("iOS"));
        openchat_ios_close(handle);
    }

    #[test]
    fn ios_qr_bridge_roundtrip() {
        let code = CString::new("weiyi:v1:invite:test-only-ios").unwrap();
        let encoded = take(openchat_ios_qr_modules(code.as_ptr()));
        let payload: Value = serde_json::from_str(&encoded).unwrap();
        let width = payload["width"].as_u64().unwrap() as usize;
        let modules = STANDARD
            .decode(payload["modules_b64"].as_str().unwrap())
            .unwrap();
        let scale = 4;
        let side = (width + 8) * scale;
        let mut image = vec![255u8; side * side];
        for yy in 0..width * scale {
            for xx in 0..width * scale {
                image[(yy + 16) * side + xx + 16] =
                    if modules[(yy / scale) * width + xx / scale] != 0 {
                        0
                    } else {
                        255
                    };
            }
        }
        let decoded = take(openchat_ios_qr_read(image.as_ptr(), side, side));
        assert_eq!(decoded, "weiyi:v1:invite:test-only-ios");
        assert!(openchat_ios_qr_read(std::ptr::null(), 1, 1).is_null());
        let one_pixel = [255u8];
        assert!(openchat_ios_qr_read(one_pixel.as_ptr(), 2049, 1).is_null());
    }
}
