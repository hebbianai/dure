//! Android's own reset: the system stops this app and erases all it keeps,
//! as "Clear storage" in the phone's settings does.

use super::DeviceResetError;
use jni::errors::Error as JniError;
use jni::objects::{JObject, JValue};
use jni::{JNIEnv, JavaVM};

/// Ask Android to erase this app's data. The app ends with it, so `Ok` is at
/// most seen for a moment.
pub fn erase() -> Result<(), DeviceResetError> {
    let context = ndk_context::android_context();
    // SAFETY: the pointer is the process's JavaVM, set once at the app's
    // start and valid for the life of the process.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }
        .map_err(|_| DeviceResetError::NotErased)?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|_| DeviceResetError::NotErased)?;
    // SAFETY: a global reference to the app's context, kept as long as the
    // process. `JObject` does not delete it.
    let context = unsafe { JObject::from_raw(context.context().cast()) };
    let erased = env.with_local_frame(8, |env| clear_application_user_data(env, &context));
    if erased.is_err() && env.exception_check().unwrap_or(false) {
        // Left pending, it would be thrown when this thread detaches.
        let _ = env.exception_clear();
    }
    match erased {
        Ok(true) => Ok(()),
        Ok(false) | Err(_) => Err(DeviceResetError::NotErased),
    }
}

fn clear_application_user_data(env: &mut JNIEnv, context: &JObject) -> Result<bool, JniError> {
    let name = env.new_string("activity")?;
    let manager = env
        .call_method(
            context,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&name)],
        )?
        .l()?;
    env.call_method(&manager, "clearApplicationUserData", "()Z", &[])?
        .z()
}
