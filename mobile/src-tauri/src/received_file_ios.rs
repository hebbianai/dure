//! Quick Look, over the app, through UIKit's document interaction controller.

use super::{forget, NOT_SHOWN, NO_APP};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_foundation::{NSString, NSURL};
use objc2_ui_kit::{
    UIDocumentInteractionController, UIDocumentInteractionControllerDelegate, UIViewController,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

struct Preview {
    /// The app's own screen, which the viewer covers.
    over: Retained<UIViewController>,
    copy: PathBuf,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DureFilePreview"]
    #[ivars = Preview]
    struct FilePreview;

    unsafe impl NSObjectProtocol for FilePreview {}

    unsafe impl UIDocumentInteractionControllerDelegate for FilePreview {
        #[unsafe(method_id(documentInteractionControllerViewControllerForPreview:))]
        fn over(&self, _: &UIDocumentInteractionController) -> Retained<UIViewController> {
            self.ivars().over.clone()
        }

        #[unsafe(method(documentInteractionControllerDidEndPreview:))]
        fn ended(&self, _: &UIDocumentInteractionController) {
            forget(&self.ivars().copy);
        }
    }
);

type Shown = (
    Retained<UIDocumentInteractionController>,
    Retained<FilePreview>,
);

thread_local! {
    /// The last one shown. UIKit holds neither of the two, and one can't be let
    /// go from its own callback, so they stay until the next.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

pub(super) fn show(
    window: &tauri::WebviewWindow,
    copy: &Path,
    _media_type: &str,
) -> Result<(), &'static str> {
    let copy = copy.to_path_buf();
    let (told, shown) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let _ = told.send(preview(webview.view_controller().cast(), copy));
        })
        .map_err(|_| NOT_SHOWN)?;
    shown.recv().map_err(|_| NOT_SHOWN)?
}

fn preview(over: *mut UIViewController, copy: PathBuf) -> Result<(), &'static str> {
    let mtm = MainThreadMarker::new().ok_or(NOT_SHOWN)?;
    // SAFETY: the window's own view controller, on the main thread.
    let over = unsafe { Retained::retain(over) }.ok_or(NOT_SHOWN)?;
    // One at a time: a second would let go of the one on screen.
    if over.presentedViewController().is_some() {
        return Err(NOT_SHOWN);
    }
    let path = NSString::from_str(copy.to_str().ok_or(NOT_SHOWN)?);
    let controller = UIDocumentInteractionController::interactionControllerWithURL(
        &NSURL::fileURLWithPath(&path),
        mtm,
    );
    let delegate = mtm.alloc().set_ivars(Preview { over, copy });
    // SAFETY: `init` of NSObject, which takes nothing.
    let delegate: Retained<FilePreview> = unsafe { msg_send![super(delegate), init] };
    controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    if !controller.presentPreviewAnimated(true) {
        return Err(NO_APP);
    }
    SHOWN.set(Some((controller, delegate)));
    Ok(())
}
