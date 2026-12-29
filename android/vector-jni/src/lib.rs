//! JNI entry points. Kotlin sends the same JSON commands the iPhone app sends.
//! The database stays inside the Rust core.

use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;
use vector_ffi::{last_open_error, record_open_error, VectorHandle};

fn java_text(env: &mut JNIEnv, value: &JString) -> Option<String> {
    env.get_string(value).ok().map(|s| s.into())
}

fn into_java(env: &mut JNIEnv, text: String) -> jstring {
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn error_json(env: &mut JNIEnv, message: &str) -> jstring {
    into_java(env, serde_json::json!({ "error": message }).to_string())
}

fn handle_from(handle: jlong) -> Option<&'static VectorHandle> {
    if handle == 0 {
        None
    } else {
        Some(unsafe { &*(handle as *const VectorHandle) })
    }
}

/// # Safety
/// Called only from the JVM with a valid path string.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_open(mut env: JNIEnv, _class: JClass, path: JString) -> jlong {
    let Some(path) = java_text(&mut env, &path) else {
        record_open_error("database path is missing or not utf-8");
        return 0;
    };
    match VectorHandle::open(std::path::Path::new(&path)) {
        Ok(handle) => Box::into_raw(Box::new(handle)) as jlong,
        Err(_) => 0,
    }
}

/// # Safety
/// Called only from the JVM after a failed `Native.open`.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_openError(mut env: JNIEnv, _class: JClass) -> jstring {
    into_java(&mut env, last_open_error())
}

/// # Safety
/// `handle` must come from `Native.open` and must not be used again.
#[no_mangle]
pub unsafe extern "system" fn Java_app_vector_Native_close(_env: JNIEnv, _class: JClass, handle: jlong) {
    if handle != 0 {
        drop(Box::from_raw(handle as *mut VectorHandle));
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
    let Some(handle) = handle_from(handle) else {
        return error_json(&mut env, "database is not open");
    };
    into_java(&mut env, handle.snapshot_json())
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
    let Some(handle) = handle_from(handle) else {
        return error_json(&mut env, "database is not open");
    };
    let Some(command) = java_text(&mut env, &command) else {
        return error_json(&mut env, "missing command");
    };
    into_java(&mut env, handle.command_json(&command))
}
