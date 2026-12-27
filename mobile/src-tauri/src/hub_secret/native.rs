//! The system text field hands bytes directly to Rust. Only the matching
//! active sheet can finish a press. A late dismissal cannot answer a new one.
use super::{Entry, Flight, Refusal};
#[cfg(any(target_os = "ios", target_os = "android"))]
use super::{Reply, Words, Zeroizing};
#[cfg(target_os = "ios")]
use std::sync::atomic::AtomicPtr;
#[cfg(any(target_os = "ios", target_os = "android"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};

type Answer = Result<Option<Entry>, Refusal>;
static SHEET: Mutex<Option<(u64, mpsc::Sender<Answer>)>> = Mutex::new(None);
#[cfg(any(target_os = "ios", target_os = "android"))]
static NEXT: AtomicU64 = AtomicU64::new(1);
static GIVING: Mutex<Weak<Flight>> = Mutex::new(Weak::new());

fn finish(id: u64, answer: Answer) {
    if let Ok(mut slot) = SHEET.lock() {
        if let Some((_, sender)) = slot.take_if(|(current, _)| *current == id) {
            if let Ok(Some(entry)) = &answer {
                let mut giving = GIVING.lock().unwrap_or_else(|e| e.into_inner());
                if giving.upgrade().is_some() {
                    let _ = sender.send(Err(Refusal::TargetUnavailable));
                    return;
                }
                *giving = Arc::downgrade(&entry.value);
            }
            let _ = sender.send(answer);
        }
    }
}

fn background() {
    super::hub_secret_leave();
    let mut giving = GIVING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(flight) = giving.upgrade() {
        flight.cancel();
    }
    *giving = Weak::new();
}

#[cfg(target_os = "ios")]
#[no_mangle]
extern "C" fn dure_secret_background() {
    background();
}

/// The iOS app's sheet (`SecretSheet.m`). The library is also linked on its
/// own as a cdylib, without the app's Objective-C, so it never names the
/// sheet's symbol: the app hands the sheet over as it loads.
#[cfg(target_os = "ios")]
type Present = unsafe extern "C" fn(*mut std::ffi::c_void, u64, *const u8, usize);
#[cfg(target_os = "ios")]
static PRESENT: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Called once by the app before `main`, so it only stores the pointer.
#[cfg(target_os = "ios")]
#[no_mangle]
extern "C" fn dure_secret_presenter(present: Present) {
    PRESENT.store(present as *mut std::ffi::c_void, Ordering::Release);
}

#[cfg(target_os = "android")]
#[no_mangle]
extern "system" fn Java_dev_hebbian_ide_mobile_MainActivity_secretBackground(
    _: jni::JNIEnv<'_>,
    _: jni::objects::JObject<'_>,
) {
    background();
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) fn show(
    window: &tauri::WebviewWindow,
    computer: &str,
    words: &Words,
    preview: &Reply,
    screen: u64,
) -> Answer {
    let data =
        serde_json::json!({ "computer":computer, "words":words, "preview":preview }).to_string();
    let (tx, rx) = mpsc::channel();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut slot = SHEET.lock().map_err(|_| Refusal::Unsupported)?;
        if slot.is_some() {
            return Err(Refusal::TargetUnavailable);
        }
        *slot = Some((id, tx));
    }
    if window
        .with_webview(move |view| {
            if screen != super::SCREEN.load(Ordering::SeqCst) {
                return finish(id, Ok(None));
            }
            #[cfg(target_os = "ios")]
            {
                let present = PRESENT.load(Ordering::Acquire);
                if present.is_null() {
                    return finish(id, Err(Refusal::Unsupported));
                }
                // SAFETY: only `dure_secret_presenter` stores here, and it
                // stores a `Present`; function and data pointers have one size
                // on iOS.
                let present =
                    unsafe { std::mem::transmute::<*mut std::ffi::c_void, Present>(present) };
                // SAFETY: on the main thread, the host owns the view controller.
                // The presenter decodes the sheet description before returning.
                unsafe { present(view.view_controller().cast(), id, data.as_ptr(), data.len()) };
            }
            #[cfg(target_os = "android")]
            view.jni_handle().exec(move |env, activity, _| {
                use jni::objects::JValue;
                if screen != super::SCREEN.load(Ordering::SeqCst) {
                    return finish(id, Ok(None));
                }
                let shown = env.new_string(data).and_then(|text| {
                    env.call_method(
                        activity,
                        "showSecret",
                        "(JLjava/lang/String;)V",
                        &[JValue::Long(id as i64), JValue::Object(&text)],
                    )
                });
                if shown.is_err() {
                    let _ = env.exception_clear();
                    finish(id, Err(Refusal::Unsupported));
                }
            });
        })
        .is_err()
    {
        finish(id, Err(Refusal::Unsupported));
    }
    // Native dismissal (including backgrounding) owns the lifetime of
    // this press. An independent timer could abandon a still visible field.
    rx.recv().unwrap_or(Ok(None))
}

#[test]
fn leaving_the_foreground_clears_a_queued_entry_and_cancels_an_in_flight_retry() {
    use super::tests::{marker, submission};
    let press = || {
        let (tx, rx) = mpsc::channel();
        *SHEET.lock().unwrap() = Some((42, tx));
        finish(
            42,
            Ok(Some(Entry {
                label: None,
                deadline_ms: None,
                value: Flight::start(marker()),
            })),
        );
        rx
    };
    let queued = press();
    background();
    let entry = queued.recv().unwrap().unwrap().unwrap();
    assert!(entry.value.remaining().is_err());
    let submitted = press().recv().unwrap().unwrap().unwrap();
    let mut attempts = 0;
    let outcome = super::submit(submission(), submitted.value, |packet| {
        attempts += 1;
        background();
        assert!(packet.send(&mut std::io::sink()).is_err());
        Err(super::Lost)
    });
    assert!(outcome == super::Outcome::Unknown);
    assert_eq!(attempts, 1);
}

#[cfg(target_os = "ios")]
#[no_mangle]
unsafe extern "C" fn dure_secret_finished(
    id: u64,
    label: *const std::ffi::c_char,
    until: i64,
    bytes: *const u8,
    length: usize,
) {
    let result = if bytes.is_null() {
        Ok(None)
    } else if length > super::secret::MAX_VALUE_BYTES {
        Err(Refusal::InvalidInput)
    } else {
        // SAFETY: the native sheet borrows its UTF-8 label and its mutable
        // byte buffer only for this synchronous callback, then wipes it.
        let label = (!label.is_null()).then(|| unsafe {
            std::ffi::CStr::from_ptr(label)
                .to_string_lossy()
                .into_owned()
        });
        let value = Zeroizing::new(unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec());
        Ok(Some(Entry {
            label,
            deadline_ms: (until != 0).then_some(until),
            value: Flight::start(value),
        }))
    };
    finish(id, result);
}

#[cfg(target_os = "android")]
#[no_mangle]
extern "system" fn Java_dev_hebbian_ide_mobile_MainActivity_secretFinished(
    mut env: jni::JNIEnv<'_>,
    _: jni::objects::JObject<'_>,
    id: i64,
    label: jni::objects::JString<'_>,
    until: i64,
    bytes: jni::objects::JByteArray<'_>,
) {
    let mut read = || -> Result<_, jni::errors::Error> {
        if bytes.is_null() {
            return Ok(None);
        }
        let label = if label.is_null() {
            None
        } else {
            Some(env.get_string(&label)?.into())
        };
        let value = Zeroizing::new(env.convert_byte_array(&bytes)?);
        Ok(Some(Entry {
            label,
            deadline_ms: (until != 0).then_some(until),
            value: Flight::start(value),
        }))
    };
    finish(
        id as u64,
        read().map_err(|_| {
            let _ = env.exception_clear();
            Refusal::InvalidInput
        }),
    );
}
