//! The file window that the box's paperclip opens, as a sheet of the box. The
//! web view's library runs it as an ordinary window of the app. Over another
//! app's full screen such a window stays on the app's own desktop, unseen,
//! with the keys, whatever it is told about desktops (macOS 15, 26 and 27). A
//! sheet shows where its window shows. Main thread only.

use std::ptr;
use std::sync::OnceLock;

use block2::{Block, RcBlock};
use objc2::ffi::object_setClass;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use tauri::{Runtime, WebviewWindow};

/// `NSModalResponseOK`.
const CHOSEN: isize = 1;

/// What tells the page which files were chosen: an `NSArray` of `NSURL`, or
/// null for none.
type Answer = Block<dyn Fn(*mut AnyObject)>;

/// Opens the file window the page asked for on the page's own window, and
/// answers the page once it closes.
extern "C-unwind" fn choose_files(
    _: &AnyObject,
    _: Sel,
    page: &AnyObject,
    wanted: &AnyObject,
    _frame: &AnyObject,
    answer: &Answer,
) {
    // SAFETY: the web view calls this on the main thread with what
    // `WKUIDelegate` declares: itself, a `WKOpenPanelParameters`, a frame and
    // a block to call once. The other messages are AppKit's own.
    unsafe {
        // One that hid since the press gets no file window: a sheet would
        // bring it back.
        let window: Option<Retained<AnyObject>> = msg_send![page, window];
        let window = window.filter(|window| {
            let shown: bool = msg_send![&**window, isVisible];
            shown
        });
        // The system makes no file window where it cannot reach its own
        // helper, as after the app was replaced on disk.
        let files: Option<Retained<AnyObject>> = msg_send![class!(NSOpenPanel), openPanel];
        let (Some(window), Some(files)) = (window, files) else {
            answer.call((ptr::null_mut(),));
            return;
        };
        let several: bool = msg_send![wanted, allowsMultipleSelection];
        let folders: bool = msg_send![wanted, allowsDirectories];
        let _: () = msg_send![&*files, setCanChooseFiles: true];
        let _: () = msg_send![&*files, setAllowsMultipleSelection: several];
        let _: () = msg_send![&*files, setCanChooseDirectories: folders];
        let (answer, chosen_in) = (answer.copy(), files.clone());
        let closed = RcBlock::new(move |how: isize| {
            let chosen: Option<Retained<AnyObject>> = if how == CHOSEN {
                msg_send![&*chosen_in, URLs]
            } else {
                None
            };
            let chosen = chosen.as_deref().map_or(ptr::null(), ptr::from_ref);
            answer.call((chosen.cast_mut(),));
        });
        let _: () = msg_send![
            &*files,
            beginSheetModalForWindow: &*window,
            completionHandler: &*closed
        ];
    }
}

/// The class `made` with [`choose_files`] in place of its own way. Made once;
/// `None` if the system refused the class.
fn on_its_window(made: &AnyClass) -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"DureQuickMessagePageDelegate", made)?;
        // SAFETY: the arguments are those `WKUIDelegate` declares for this
        // selector, and it answers nothing.
        unsafe {
            builder.add_method(
                sel!(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:),
                choose_files as extern "C-unwind" fn(_, _, _, _, _, _),
            );
        }
        Some(builder.register())
    })
}

/// Has the page of `window`, the box, open its file window on the box. The
/// app's other windows keep the library's way. An error leaves the box with
/// it too.
pub(in crate::quick_message) fn open_on<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<(), String> {
    window
        .with_webview(|webview| {
            // SAFETY: the box's live `WKWebView`, on the main thread.
            if let Err(error) = unsafe { take_over(&*webview.inner().cast::<AnyObject>()) } {
                eprintln!("[quick-message] the box's file window opens apart from it: {error}");
            }
        })
        .map_err(|error| error.to_string())
}

/// Gives the delegate of `page` the class that opens files on its window. The
/// class only answers one message of its own, and adds nothing to the object.
///
/// # Safety
///
/// `page` is a live `WKWebView`, and this is the main thread.
unsafe fn take_over(page: &AnyObject) -> Result<(), &'static str> {
    let delegate: Option<Retained<AnyObject>> = msg_send![page, UIDelegate];
    let delegate = delegate.ok_or("its page has no delegate")?;
    let made = delegate.class();
    let class = on_its_window(made).ok_or("the system made no class for its page's delegate")?;
    if class.superclass() != Some(made) {
        return Err("its page's delegate is of another class");
    }
    object_setClass(Retained::as_ptr(&delegate).cast_mut(), class);
    Ok(())
}

/// Closes the file window on `window`, if one is open, with nothing chosen:
/// the window is about to hide or to be destroyed.
///
/// # Safety
///
/// `window` is a live `NSWindow`, and this is the main thread.
pub(super) unsafe fn close_on(window: &AnyObject) {
    let sheet: Option<Retained<AnyObject>> = msg_send![window, attachedSheet];
    let Some(sheet) = sheet else {
        return;
    };
    let opens_files: bool = msg_send![&*sheet, isKindOfClass: class!(NSOpenPanel)];
    if opens_files {
        let _: () = msg_send![&*sheet, cancel: ptr::null::<AnyObject>()];
    }
}
