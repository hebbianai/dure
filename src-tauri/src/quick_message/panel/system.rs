//! What AppKit is asked for the box as a panel. Everything here but
//! [`come_forward`] runs on the main thread, where AppKit's windows live.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::ffi::{
    class_getInstanceSize, objc_release, objc_retain, object_getClass, object_setClass,
};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationDidHideNotification, NSRunningApplication,
    NSWorkspace, NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSString, NSURL};
use tauri::{AppHandle, Runtime, WebviewWindow};

use super::{files, fits, press_leaves, Owner};

/// `NSWindowStyleMaskNonactivatingPanel`: taking the keys does not bring the
/// panel's app to the front.
const NONACTIVATING_PANEL: usize = 1 << 7;
/// `NSWindowCollectionBehaviorCanJoinAllSpaces`.
const CAN_JOIN_ALL_SPACES: usize = 1 << 0;
/// `NSWindowCollectionBehaviorFullScreenAuxiliary`: it may show on the
/// desktop of another window in full screen.
const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
/// `NSEventMaskLeftMouseDown`, `NSEventMaskRightMouseDown` and
/// `NSEventMaskOtherMouseDown`.
const MOUSE_DOWN: u64 = (1 << 1) | (1 << 3) | (1 << 25);
/// `NSEventMaskKeyDown`.
const KEY_DOWN: u64 = 1 << 10;
/// `NSEventTypeKeyDown`.
const KEY_DOWN_TYPE: usize = 10;
/// `NSApplicationActivationPolicyRegular`: an app with a place in the Dock.
const REGULAR: isize = 0;

/// The box's window while it has a panel's class.
pub(in crate::quick_message) struct Panel {
    /// One reference of ours to the window. It is let go only once the window
    /// has its first class back, so the window is never destroyed as a panel:
    /// if nothing turns it back, it stays in memory, closed.
    window: NonNull<AnyObject>,
    /// The class the window was made with.
    first: &'static AnyClass,
}

// SAFETY: the window is touched on the main thread only, where it was made;
// another thread only carries this from one main-thread call to the next.
unsafe impl Send for Panel {}

impl Panel {
    /// Gives the window its first style and class back and lets go of it. Its
    /// page's file window goes first.
    pub(in crate::quick_message) fn turn_back(self) {
        let window = self.window.as_ptr();
        // SAFETY: our reference keeps the window alive until the last line,
        // and it is an `NSWindow` of the class this was turned from.
        unsafe {
            files::close_on(&*window);
            let style: usize = msg_send![window, styleMask];
            let _: () = msg_send![window, setStyleMask: style & !NONACTIVATING_PANEL];
            object_setClass(window, self.first);
            objc_release(window);
        }
    }
}

extern "C-unwind" fn yes(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}

extern "C-unwind" fn no(_: &AnyObject, _: Sel) -> Bool {
    Bool::NO
}

/// A panel that takes the keys though it has no title bar, and is never its
/// app's main window. Made once; `None` if the system refused the class.
fn panel_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"DureQuickMessagePanel", class!(NSPanel))?;
        // SAFETY: both selectors take no argument and answer a `BOOL`, as
        // `NSWindow` declares them.
        unsafe {
            builder.add_method(
                sel!(canBecomeKeyWindow),
                yes as extern "C-unwind" fn(_, _) -> _,
            );
            builder.add_method(
                sel!(canBecomeMainWindow),
                no as extern "C-unwind" fn(_, _) -> _,
            );
        }
        Some(builder.register())
    })
}

fn native<R: Runtime>(window: &WebviewWindow<R>) -> Result<NonNull<AnyObject>, String> {
    let window = window.ns_window().map_err(|error| error.to_string())?;
    NonNull::new(window.cast::<AnyObject>())
        .ok_or_else(|| "the box has no native window".to_owned())
}

/// Turns the box's window into a panel that takes the keys without bringing
/// the app to the front and may show over another app's full screen. An
/// error leaves the window as it was made.
pub(in crate::quick_message) fn turn<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<Panel, String> {
    let window = native(window)?;
    let panel = panel_class().ok_or("the system made no class for the panel")?;
    let object = window.as_ptr();
    // SAFETY: `object` is the box's live `NSWindow`, and this is the main
    // thread. A panel has the same messages as a window, and its objects are
    // no larger than the window that was made, which is checked first.
    unsafe {
        let first = object_getClass(object)
            .as_ref()
            .ok_or("the window has no class")?;
        if !fits(class_getInstanceSize(panel), class_getInstanceSize(first)) {
            return Err("a panel is larger than the window that was made".to_owned());
        }
        objc_retain(object);
        object_setClass(object, panel);
        let style: usize = msg_send![object, styleMask];
        let _: () = msg_send![object, setStyleMask: style | NONACTIVATING_PANEL];
        let desktops: usize = msg_send![object, collectionBehavior];
        let _: () = msg_send![
            object,
            setCollectionBehavior: desktops | CAN_JOIN_ALL_SPACES | FULL_SCREEN_AUXILIARY
        ];
        // A panel hides when its app leaves the front, unless told not to.
        let _: () = msg_send![object, setHidesOnDeactivate: false];
        // The box shows while the app is hidden too, as after Command+H: its
        // showing no longer brings the app forward, which showed it again.
        let _: () = msg_send![object, setCanHide: false];
        Ok(Panel { window, first })
    }
}

/// Whether the box is on the desktop the person is looking at. A box that
/// shows elsewhere must not keep the keys.
pub(in crate::quick_message) fn on_the_desktop_in_front<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<bool, String> {
    let window = native(window)?;
    // SAFETY: the box's live `NSWindow`, on the main thread.
    Ok(unsafe { msg_send![window.as_ptr(), isOnActiveSpace] })
}

/// Who owns the window a press in another program landed on.
fn owner(event: NonNull<AnyObject>) -> Option<Owner> {
    // SAFETY: `event` is the `NSEvent` AppKit hands its monitor, on the main
    // thread; the classes are AppKit's own.
    unsafe {
        let mut number: isize = msg_send![event.as_ptr(), windowNumber];
        if number <= 0 {
            let at: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            number = msg_send![
                class!(NSWindow),
                windowNumberAtPoint: at,
                belowWindowWithWindowNumber: 0isize
            ];
        }
        let pid = crate::quick_message::capture::window_owner(u32::try_from(number).ok()?)?;
        if pid == i64::from(std::process::id()) {
            return Some(Owner::Own);
        }
        let app: Option<Retained<AnyObject>> = msg_send![
            class!(NSRunningApplication),
            runningApplicationWithProcessIdentifier: i32::try_from(pid).ok()?
        ];
        Some(kind(&*app?).0)
    }
}

/// What `app` is to the box, and its process.
///
/// # Safety
///
/// `app` is an `NSRunningApplication`.
unsafe fn kind(app: &AnyObject) -> (Owner, i32) {
    let pid: i32 = msg_send![app, processIdentifier];
    if i64::from(pid) == i64::from(std::process::id()) {
        return (Owner::Own, pid);
    }
    let policy: isize = msg_send![app, activationPolicy];
    let bundle: Option<Retained<NSURL>> = msg_send![app, bundleURL];
    let path =
        bundle.and_then(|bundle| -> Option<Retained<NSString>> { msg_send![&*bundle, path] });
    let path = path.map(|path| path.to_string());
    let identifier: Option<Retained<NSString>> = msg_send![app, bundleIdentifier];
    let own_helper = identifier
        .as_deref()
        .is_some_and(|id| id.to_string() == dure_dictation::helper::HELPER_BUNDLE_ID);
    (
        Owner::of(policy == REGULAR, path.as_deref(), own_helper),
        pid,
    )
}

/// Who has the front now, and as which process.
pub(in crate::quick_message) fn in_front_now() -> Option<(Owner, i32)> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    // SAFETY: the `NSRunningApplication` AppKit has just handed over.
    Some(unsafe { kind(&app) })
}

/// Whether the person hid the app, as Command+H does.
pub(in crate::quick_message) fn app_is_hidden() -> bool {
    // SAFETY: AppKit's own shared object, on the main thread.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        msg_send![app, isHidden]
    }
}

/// Asks the system to bring the app of the process `pid` forward, from any
/// thread. An app that has quit stays gone.
pub(in crate::quick_message) fn come_forward(pid: i32) {
    autoreleasepool(|_| {
        if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    });
}

/// The app a workspace notification names, if it names one.
fn named(notification: NonNull<NSNotification>) -> Option<(Owner, i32)> {
    // SAFETY: AppKit's own notification, read on the thread it is posted on;
    // what it holds under this key is an `NSRunningApplication`.
    unsafe {
        let info: Option<Retained<AnyObject>> = msg_send![notification.as_ptr(), userInfo];
        let app: Option<Retained<AnyObject>> =
            msg_send![&*info?, objectForKey: NSWorkspaceApplicationKey];
        Some(kind(&*app?))
    }
}

/// Closes the file window that the box's page has open, if one is, with
/// nothing chosen.
pub(in crate::quick_message) fn close_files<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<(), String> {
    let window = native(window)?;
    // SAFETY: the box's live `NSWindow`, on the main thread.
    unsafe { files::close_on(window.as_ref()) };
    Ok(())
}

/// Gives the box the keys, if its window does not have them. A file window
/// open on the box takes them instead.
pub(in crate::quick_message) fn take_keys<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<(), String> {
    let window = native(window)?;
    // SAFETY: the box's live `NSWindow`, on the main thread.
    unsafe {
        let sheet: Option<Retained<AnyObject>> = msg_send![window.as_ptr(), attachedSheet];
        let takes = sheet.as_deref().unwrap_or(window.as_ref());
        let has_them: bool = msg_send![takes, isKeyWindow];
        if !has_them {
            let _: () = msg_send![takes, makeKeyWindow];
        }
    }
    Ok(())
}

/// Starts telling the box where the person is, for as long as the app runs:
/// a press in another program and another app coming to the front say that
/// the person left the box, unless it is one of the system's helpers; a key
/// or a press in one of the app's own windows says where in the app the
/// person is. The box does not hide with the app, so hiding the app from the
/// box says they left it too.
pub(in crate::quick_message) fn watch<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    let outside = RcBlock::new(move |event: NonNull<AnyObject>| {
        if press_leaves(owner(event)) {
            crate::quick_message::person_left(&handle);
        }
    });
    let handle = app.clone();
    let inside = RcBlock::new(move |event: NonNull<AnyObject>| -> *mut AnyObject {
        // SAFETY: the `NSEvent` AppKit hands its monitor.
        let (window, event_type): (*mut AnyObject, usize) = unsafe {
            (
                msg_send![event.as_ptr(), window],
                msg_send![event.as_ptr(), type],
            )
        };
        crate::quick_message::person_touched(
            &handle,
            window.cast::<c_void>(),
            event_type != KEY_DOWN_TYPE,
        );
        event.as_ptr()
    });
    let handle = app.clone();
    let activated = RcBlock::new(move |notification: NonNull<NSNotification>| {
        crate::quick_message::came_to_the_front(&handle, named(notification));
    });
    let handle = app.clone();
    let hidden = RcBlock::new(move |_: NonNull<NSNotification>| {
        crate::quick_message::person_left(&handle);
    });
    // SAFETY: AppKit's own classes, on the main thread. AppKit keeps each
    // block; what it hands back is kept too, since nothing here ever stops.
    unsafe {
        let pressed: Option<Retained<AnyObject>> = msg_send![
            class!(NSEvent),
            addGlobalMonitorForEventsMatchingMask: MOUSE_DOWN,
            handler: &*outside
        ];
        std::mem::forget(pressed);
        let touched: Option<Retained<AnyObject>> = msg_send![
            class!(NSEvent),
            addLocalMonitorForEventsMatchingMask: MOUSE_DOWN | KEY_DOWN,
            handler: &*inside
        ];
        std::mem::forget(touched);
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        std::mem::forget(center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidActivateApplicationNotification),
            None,
            None,
            &activated,
        ));
        let center = NSNotificationCenter::defaultCenter();
        std::mem::forget(center.addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidHideNotification),
            None,
            None,
            &hidden,
        ));
    }
}
