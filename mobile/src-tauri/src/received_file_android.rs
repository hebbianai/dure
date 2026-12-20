//! The app the person has for a file's kind, through an `ACTION_VIEW` intent.
//! It may read this one file, through the app's `FileProvider`.

use super::{kinds, NOT_SHOWN, NO_APP};
use jni::errors::Error as JniError;
use jni::objects::{JClass, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::path::Path;

/// `Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_GRANT_READ_URI_PERMISSION`.
const FLAGS: i32 = 0x1000_0000 | 1;
/// Local references the call may hold at once, freed when it returns.
const LOCAL_REFERENCES: i32 = 32;

pub(super) fn show(
    _: &tauri::WebviewWindow,
    copy: &Path,
    media_type: &str,
) -> Result<(), &'static str> {
    let copy = copy.to_str().ok_or(NOT_SHOWN)?;
    let android = ndk_context::android_context();
    // SAFETY: the process's JavaVM, set once at the app's start and valid for
    // the life of the process.
    let vm = unsafe { JavaVM::from_raw(android.vm().cast()) }.map_err(|_| NOT_SHOWN)?;
    let mut env = vm.attach_current_thread().map_err(|_| NOT_SHOWN)?;
    // SAFETY: a global reference to the app's context, held as long as the VM.
    let context = unsafe { JObject::from_raw(android.context().cast()) };
    let by_name = env
        .with_local_frame(LOCAL_REFERENCES, |env| kind_by_name(env, copy))
        .map_err(|_| refusal(&mut env))?;
    let mut shown = Err(NO_APP);
    for kind in kinds(media_type, by_name.as_deref()) {
        shown = env
            .with_local_frame(LOCAL_REFERENCES, |env| start(env, &context, copy, kind))
            .map_err(|_| refusal(&mut env));
        if shown != Err(NO_APP) {
            break;
        }
    }
    shown
}

fn start(env: &mut JNIEnv, context: &JObject, copy: &str, kind: &str) -> Result<(), JniError> {
    let path = env.new_string(copy)?;
    let file = env.new_object(
        "java/io/File",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&path)],
    )?;
    let package = env
        .call_method(context, "getPackageName", "()Ljava/lang/String;", &[])?
        .l()?;
    let suffix = env.new_string(".fileprovider")?;
    let authority = env
        .call_method(
            &package,
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&suffix)],
        )?
        .l()?;
    // A thread of ours finds only the system's classes by name. The app's own
    // come from its loader.
    let loader = env
        .call_method(context, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
        .l()?;
    let name = env.new_string("androidx.core.content.FileProvider")?;
    let provider: JClass = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )?
        .l()?
        .into();
    let uri = env
        .call_static_method(
            &provider,
            "getUriForFile",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/io/File;)Landroid/net/Uri;",
            &[
                JValue::Object(context),
                JValue::Object(&authority),
                JValue::Object(&file),
            ],
        )?
        .l()?;
    let action = env.new_string("android.intent.action.VIEW")?;
    let intent = env.new_object(
        "android/content/Intent",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&action)],
    )?;
    let kind = env.new_string(kind)?;
    env.call_method(
        &intent,
        "setDataAndType",
        "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&uri), JValue::Object(&kind)],
    )?;
    env.call_method(
        &intent,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(FLAGS)],
    )?;
    env.call_method(
        context,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[JValue::Object(&intent)],
    )?;
    Ok(())
}

/// The kind Android knows the file's extension for.
fn kind_by_name(env: &mut JNIEnv, copy: &str) -> Result<Option<String>, JniError> {
    let Some(extension) = Path::new(copy).extension().and_then(|it| it.to_str()) else {
        return Ok(None);
    };
    let extension = env.new_string(extension.to_lowercase())?;
    let kinds = env
        .call_static_method(
            "android/webkit/MimeTypeMap",
            "getSingleton",
            "()Landroid/webkit/MimeTypeMap;",
            &[],
        )?
        .l()?;
    let kind: JString = env
        .call_method(
            &kinds,
            "getMimeTypeFromExtension",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&extension)],
        )?
        .l()?
        .into();
    if kind.is_null() {
        return Ok(None);
    }
    let kind = env.get_string(&kind)?.into();
    Ok(Some(kind))
}

/// Why it did not start, with any exception cleared: returning to Java with
/// one would raise it there.
fn refusal(env: &mut JNIEnv) -> &'static str {
    let thrown = env.exception_occurred();
    let _ = env.exception_clear();
    let no_app = thrown.is_ok_and(|thrown| {
        !thrown.is_null()
            && env
                .is_instance_of(&thrown, "android/content/ActivityNotFoundException")
                .unwrap_or(false)
    });
    if no_app {
        NO_APP
    } else {
        NOT_SHOWN
    }
}
