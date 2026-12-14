//! Android's credential store: sealed files ([`SealedFiles`]) in the
//! configuration folder, under one AES-256-GCM key made in this device's
//! Keystore and reached through JNI.
//!
//! The key cannot be exported: only the Keystore encrypts and decrypts with
//! it. It needs no unlock beyond the one the app's own storage needs, so the
//! app can reach a computer in the background, and it goes when the app is
//! uninstalled. The Keystore picks each nonce. The sealed files decide when
//! the key may be made ([`Sealer::ready`]).

use super::sealed_files::{SealedFiles, Sealer};
use super::{CredentialError, CredentialStore};
use jni::errors::Error as JniError;
use jni::objects::{GlobalRef, JByteArray, JObject, JObjectArray, JValue};
use jni::{JNIEnv, JavaVM};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// The store, once [`open`] named its folder.
static STORE: OnceLock<SealedFiles<Keystore>> = OnceLock::new();

/// Keep this run's credentials in `folder`, opened once, at start.
pub(super) fn open(folder: &Path) {
    STORE.get_or_init(|| SealedFiles::new(folder.to_path_buf(), Keystore::default()));
}

/// The store, once it is open.
pub(super) fn store() -> Option<&'static dyn CredentialStore> {
    STORE
        .get()
        .map(|store| store as &'static dyn CredentialStore)
}

/// The key's alias in this app's Keystore.
const ALIAS: &str = "dev.hebbian.ide.mobile.credentials";
const PROVIDER: &str = "AndroidKeyStore";
const TRANSFORMATION: &str = "AES/GCM/NoPadding";
/// `KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT`.
const PURPOSES: i32 = 1 | 2;
/// `Cipher.ENCRYPT_MODE` and `Cipher.DECRYPT_MODE`.
const ENCRYPT_MODE: i32 = 1;
const DECRYPT_MODE: i32 = 2;
const KEY_BITS: i32 = 256;
const TAG_BITS: i32 = 128;
/// Local references a call may hold at once, freed when it returns.
const LOCAL_REFERENCES: i32 = 32;

/// Which step failed, as the code a [`CredentialError`] carries: negative,
/// so it is never read as a file system's error number.
#[derive(Clone, Copy)]
enum Step {
    /// This thread could not reach Java.
    Attach = -101,
    /// The Keystore could not be loaded, or the key not read or made.
    Key = -102,
    Encrypt = -103,
    Decrypt = -104,
}

impl Step {
    /// The error for this step. Without a key there is no store to use;
    /// whether that leaves the run to files is the sealed files' call.
    fn error(self) -> CredentialError {
        match self {
            Self::Attach | Self::Key => CredentialError::Unavailable(self as i32),
            Self::Encrypt | Self::Decrypt => CredentialError::Refused(self as i32),
        }
    }
}

/// What a call inside a local frame failed with.
enum Fault {
    /// The frame itself could not be made or let go.
    Jni,
    Credential(CredentialError),
}

impl From<JniError> for Fault {
    fn from(_: JniError) -> Self {
        Self::Jni
    }
}

/// The Keystore key, and what is encrypted with it.
#[derive(Default)]
pub(super) struct Keystore {
    /// The key, once read or made. The lock also keeps two first uses from
    /// each making a key under the one alias.
    key: Mutex<Option<GlobalRef>>,
}

impl Keystore {
    /// The key from the Keystore, made there first only when `make`.
    fn key(&self, env: &mut JNIEnv, make: bool) -> Result<GlobalRef, CredentialError> {
        let mut held = self.key.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(key) = held.as_ref() {
            return Ok(key.clone());
        }
        let found = framed(env, Step::Key, |env| {
            let key = read_key(env)?;
            if key.is_null() {
                return Ok(None);
            }
            env.new_global_ref(key).map(Some)
        })?;
        let key = match found {
            Some(key) => key,
            None if make => framed(env, Step::Key, |env| {
                let key = make_key(env)?;
                env.new_global_ref(key)
            })?,
            None => return Err(CredentialError::KeyMissing),
        };
        *held = Some(key.clone());
        Ok(key)
    }
}

impl Sealer for Keystore {
    fn ready(&self, make: bool) -> Result<(), CredentialError> {
        let vm = java_vm()?;
        let mut env = attach(&vm)?;
        self.key(&mut env, make).map(|_| ())
    }

    fn encrypt(&self, bound: &[u8], plain: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CredentialError> {
        let vm = java_vm()?;
        let mut env = attach(&vm)?;
        let key = self.key(&mut env, false)?;
        framed(&mut env, Step::Encrypt, |env| {
            let cipher = cipher(env)?;
            env.call_method(
                &cipher,
                "init",
                "(ILjava/security/Key;)V",
                &[JValue::Int(ENCRYPT_MODE), JValue::Object(key.as_obj())],
            )?;
            let sealed = finish(env, &cipher, bound, plain)?;
            let nonce = JByteArray::from(env.call_method(&cipher, "getIV", "()[B", &[])?.l()?);
            Ok((env.convert_byte_array(&nonce)?, sealed))
        })
    }

    fn decrypt(
        &self,
        bound: &[u8],
        nonce: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CredentialError> {
        let vm = java_vm()?;
        let mut env = attach(&vm)?;
        let key = self.key(&mut env, false)?;
        framed(&mut env, Step::Decrypt, |env| {
            let cipher = cipher(env)?;
            let nonce = env.byte_array_from_slice(nonce)?;
            let spec = env.new_object(
                "javax/crypto/spec/GCMParameterSpec",
                "(I[B)V",
                &[JValue::Int(TAG_BITS), JValue::Object(&nonce)],
            )?;
            env.call_method(
                &cipher,
                "init",
                "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                &[
                    JValue::Int(DECRYPT_MODE),
                    JValue::Object(key.as_obj()),
                    JValue::Object(&spec),
                ],
            )?;
            finish(env, &cipher, bound, sealed)
        })
    }
}

/// The process's Java VM, which the app's start handed to `ndk-context`.
fn java_vm() -> Result<JavaVM, CredentialError> {
    let vm = ndk_context::android_context().vm();
    // SAFETY: the pointer is the process's JavaVM, set once at the app's
    // start and valid for the life of the process.
    unsafe { JavaVM::from_raw(vm.cast()) }.map_err(|_| Step::Attach.error())
}

/// This thread, attached to `vm` while the guard lives (left attached if it
/// already was).
fn attach(vm: &JavaVM) -> Result<jni::AttachGuard<'_>, CredentialError> {
    vm.attach_current_thread().map_err(|_| Step::Attach.error())
}

/// Run `work` in a local frame, so the references it makes are freed when it
/// returns, and turn what it threw into the step's error. No exception is
/// left pending on any path: returning to Java with one would raise it
/// there, or end the app when this thread detaches.
fn framed<T>(
    env: &mut JNIEnv,
    step: Step,
    work: impl FnOnce(&mut JNIEnv) -> Result<T, JniError>,
) -> Result<T, CredentialError> {
    let outcome = env.with_local_frame(LOCAL_REFERENCES, |env| {
        work(env).map_err(|error| Fault::Credential(thrown(env, step, error)))
    });
    if outcome.is_err() && env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    outcome.map_err(|fault| match fault {
        Fault::Credential(error) => error,
        Fault::Jni => step.error(),
    })
}

/// The error a failed call is, with any exception cleared. One that says a
/// seal did not open (a tag that does not match: another key, another
/// binding, a changed file) is [`CredentialError::NotReadBack`].
fn thrown(env: &mut JNIEnv, step: Step, error: JniError) -> CredentialError {
    let exception = env.exception_occurred();
    let _ = env.exception_clear();
    if !matches!(error, JniError::JavaException) {
        return step.error();
    }
    let Ok(exception) = exception else {
        return step.error();
    };
    if exception.is_null() {
        return step.error();
    }
    let unopened = env
        .is_instance_of(&exception, "javax/crypto/AEADBadTagException")
        .unwrap_or(false);
    let _ = env.exception_clear();
    if unopened {
        CredentialError::NotReadBack
    } else {
        step.error()
    }
}

/// The key under [`ALIAS`], or null when the Keystore has none.
fn read_key<'local>(env: &mut JNIEnv<'local>) -> Result<JObject<'local>, JniError> {
    let provider = env.new_string(PROVIDER)?;
    let keystore = env
        .call_static_method(
            "java/security/KeyStore",
            "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;",
            &[JValue::Object(&provider)],
        )?
        .l()?;
    env.call_method(
        &keystore,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::Object(&JObject::null())],
    )?;
    let alias = env.new_string(ALIAS)?;
    env.call_method(
        &keystore,
        "getKey",
        "(Ljava/lang/String;[C)Ljava/security/Key;",
        &[JValue::Object(&alias), JValue::Object(&JObject::null())],
    )?
    .l()
}

/// A new key under [`ALIAS`]: AES-256, GCM with no padding, for encrypting
/// and decrypting, with the Keystore picking every nonce.
fn make_key<'local>(env: &mut JNIEnv<'local>) -> Result<JObject<'local>, JniError> {
    const BUILDER: &str = "Landroid/security/keystore/KeyGenParameterSpec$Builder;";
    let provider = env.new_string(PROVIDER)?;
    let algorithm = env.new_string("AES")?;
    let generator = env
        .call_static_method(
            "javax/crypto/KeyGenerator",
            "getInstance",
            "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
            &[JValue::Object(&algorithm), JValue::Object(&provider)],
        )?
        .l()?;
    let alias = env.new_string(ALIAS)?;
    let builder = env.new_object(
        "android/security/keystore/KeyGenParameterSpec$Builder",
        "(Ljava/lang/String;I)V",
        &[JValue::Object(&alias), JValue::Int(PURPOSES)],
    )?;
    let modes = strings(env, "GCM")?;
    env.call_method(
        &builder,
        "setBlockModes",
        format!("([Ljava/lang/String;){BUILDER}"),
        &[JValue::Object(&modes)],
    )?;
    let paddings = strings(env, "NoPadding")?;
    env.call_method(
        &builder,
        "setEncryptionPaddings",
        format!("([Ljava/lang/String;){BUILDER}"),
        &[JValue::Object(&paddings)],
    )?;
    env.call_method(
        &builder,
        "setKeySize",
        format!("(I){BUILDER}"),
        &[JValue::Int(KEY_BITS)],
    )?;
    let spec = env
        .call_method(
            &builder,
            "build",
            "()Landroid/security/keystore/KeyGenParameterSpec;",
            &[],
        )?
        .l()?;
    env.call_method(
        &generator,
        "init",
        "(Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[JValue::Object(&spec)],
    )?;
    env.call_method(&generator, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?
        .l()
}

/// A one-string `String[]`, for the builder's varargs.
fn strings<'local>(
    env: &mut JNIEnv<'local>,
    value: &str,
) -> Result<JObjectArray<'local>, JniError> {
    let value = env.new_string(value)?;
    env.new_object_array(1, "java/lang/String", &value)
}

fn cipher<'local>(env: &mut JNIEnv<'local>) -> Result<JObject<'local>, JniError> {
    let transformation = env.new_string(TRANSFORMATION)?;
    env.call_static_method(
        "javax/crypto/Cipher",
        "getInstance",
        "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
        &[JValue::Object(&transformation)],
    )?
    .l()
}

/// Bind `cipher` to `bound` and run it over `input`. Both Java arrays are
/// zeroed once the cipher is done, so the plain side (the input when
/// encrypting, the output when decrypting) does not wait in the heap for the
/// collector.
fn finish(
    env: &mut JNIEnv,
    cipher: &JObject,
    bound: &[u8],
    input: &[u8],
) -> Result<Vec<u8>, JniError> {
    let bound = env.byte_array_from_slice(bound)?;
    env.call_method(cipher, "updateAAD", "([B)V", &[JValue::Object(&bound)])?;
    let input_array = env.byte_array_from_slice(input)?;
    // A call that threw leaves its exception pending, and no JNI call may
    // follow it: the arrays are zeroed only after the cipher succeeded.
    let output_array = JByteArray::from(
        env.call_method(cipher, "doFinal", "([B)[B", &[JValue::Object(&input_array)])?
            .l()?,
    );
    zero(env, &input_array, input.len())?;
    let output = env.convert_byte_array(&output_array)?;
    zero(env, &output_array, output.len())?;
    Ok(output)
}

/// Overwrite the first `length` bytes of `array` with zeros.
fn zero(env: &JNIEnv, array: &JByteArray, length: usize) -> Result<(), JniError> {
    env.set_byte_array_region(array, 0, &vec![0; length])
}
