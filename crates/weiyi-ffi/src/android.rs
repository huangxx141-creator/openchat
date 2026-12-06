use super::*;
use jni::{
    JNIEnv,
    objects::{JByteArray, JObject, JString},
    sys::jlong,
};
use zeroize::Zeroizing;

// Retain the legacy symbol for ABI detection, never accept a key from Dart on Android.
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_core_init(
    _config: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut WeiYiClientHandle {
    write_error_out(
        error_out,
        "native_init_required",
        "Android must open the database through Keystore",
    );
    ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_im_weiyi_android_KeystoreBridge_nativeOpenCore(
    mut env: JNIEnv,
    _this: JObject,
    path: JString,
    raw_key: JByteArray,
    level: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| -> Option<jlong> {
        if env.get_array_length(&raw_key).ok()? != 32 {
            return None;
        }
        let path: String = env.get_string(&path).ok()?.into();
        let level: String = env.get_string(&level).ok()?.into();
        let level = match level.as_str() {
            "strong_box" => KeystoreSecurityLevel::StrongBox,
            "tee" => KeystoreSecurityLevel::Tee,
            "software" => KeystoreSecurityLevel::Software,
            _ => return None,
        };
        let mut bytes = Zeroizing::new([0i8; 32]);
        env.get_byte_array_region(&raw_key, 0, &mut bytes[..])
            .ok()?;
        let key = SqlCipherKey::from_bytes(bytes.map(|b| b as u8));
        let client = WeiYiClient::open(
            WeiYiClientConfig::new(path, false),
            &StaticMasterKeyProvider::new(key, level),
        )
        .ok()?;
        let client = std::sync::Arc::new(Mutex::new(client));
        let io = super::mobile_io::MobileIo::new(client.clone()).ok()?;
        Some(Box::into_raw(Box::new(WeiYiClientHandle {
            client,
            io,
            screen: Mutex::new(mobile::State::default()),
        })) as jlong)
    }))
    .ok()
    .flatten()
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_im_weiyi_android_MainActivity_nativeStep(
    mut env: JNIEnv,
    _class: JObject,
    handle: jlong,
    event: JString,
) -> jni::sys::jstring {
    let response = catch_unwind(AssertUnwindSafe(|| -> Option<Value> {
        let h = unsafe { (handle as *mut WeiYiClientHandle).as_ref() }?;
        let raw: String = env.get_string(&event).ok()?.into();
        let event: Value = serde_json::from_str(&raw).ok()?;
        let mut state = h.screen.lock().ok()?;
        let mut client = h.client.lock().ok()?;
        if event["action"] == "background" {
            client.interrupt_io();
        }
        let mut view = state.step(
            &mut super::mobile_io::ViewBackend {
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
    .unwrap_or_else(
        || json!({"title":"OpenChat","notice":"无法读取客户端状态，请重新打开应用","items":[]}),
    );
    env.new_string(response.to_string())
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_im_weiyi_android_MainActivity_nativeClose(
    _env: JNIEnv,
    _class: JObject,
    handle: jlong,
) {
    weiyi_core_shutdown(handle as *mut WeiYiClientHandle)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_im_weiyi_android_QrHardware_nativeModules(
    mut env: JNIEnv,
    _class: JObject,
    code: JString,
    legacy: jni::sys::jboolean,
) -> jni::sys::jbyteArray {
    catch_unwind(AssertUnwindSafe(|| {
        let s: String = env.get_string(&code).ok()?.into();
        env.byte_array_from_slice(&mobile::qr::encode(&s, legacy != 0)?)
            .ok()
            .map(|a| a.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_im_weiyi_android_QrHardware_nativeRead(
    env: JNIEnv,
    _class: JObject,
    w: i32,
    h: i32,
    frame: JByteArray,
) -> jni::sys::jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if !(1..=2048).contains(&w) || !(1..=2048).contains(&h) {
            return None;
        }
        let n = (w * h) as usize;
        if (env.get_array_length(&frame).ok()? as usize) < n {
            return None;
        }
        let mut y = vec![0i8; n];
        env.get_byte_array_region(&frame, 0, &mut y).ok()?;
        // i8 and u8 have identical representation; borrow only the luminance plane.
        let pixels = unsafe { std::slice::from_raw_parts(y.as_ptr().cast::<u8>(), n) };
        let s = mobile::qr::read(w as usize, h as usize, pixels)?;
        env.new_string(s).ok().map(|s| s.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}
