//! JNI entry points. Kotlin sends the same JSON commands the iPhone app sends.
//! The database stays inside the Rust core.

use std::ffi::{CStr, CString};

use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;
use vector_ffi::{vector_close, vector_command, vector_open, vector_snapshot, vector_string_free, VectorHandle};

fn java_string(env: &mut JNIEnv, value: &JString) -> Option<CString> {
    let text = env.get_string(value).ok()?;
    CString::new(text.to_bytes()).ok()
}

fn into_java(env: &mut JNIEnv, raw: *mut std::os::raw::c_char) -> jstring {
    if raw.is_null() {
        return std::ptr::null_mut();
    }
    let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
    unsafe { vector_string_free(raw) };
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn error_json(env: &mut JNIEnv, message: &str) -> jstring {
    let body = serde_json_error(message);
    env.new_string(body).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn serde_json_error(message: &str) -> String {
    let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{{\"error\":\"{escaped}\"}}")
}

/// # Safety
/// Called only from the JVM with a valid path string.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_open(mut env: JNIEnv, _class: JClass, path: JString) -> jlong {
    let Some(path) = java_string(&mut env, &path) else { return 0 };
    unsafe { vector_open(path.as_ptr()) as jlong }
}

/// # Safety
/// `handle` must come from `Native.open` and must not be used again.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_close(_env: JNIEnv, _class: JClass, handle: jlong) {
    if handle != 0 {
        unsafe { vector_close(handle as *mut VectorHandle) };
    }
}

/// # Safety
/// `handle` must be a live pointer from `Native.open`.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_snapshot(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    if handle == 0 {
        return error_json(&mut env, "database is not open");
    }
    let raw = unsafe { vector_snapshot(handle as *mut VectorHandle) };
    into_java(&mut env, raw)
}

/// # Safety
/// `handle` must be live, and `command` must be a JSON object string.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_command(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    command: JString,
) -> jstring {
    if handle == 0 {
        return error_json(&mut env, "database is not open");
    }
    let Some(command) = java_string(&mut env, &command) else {
        return error_json(&mut env, "missing command");
    };
    let raw = unsafe { vector_command(handle as *mut VectorHandle, command.as_ptr()) };
    into_java(&mut env, raw)
}
