//! Who asked this app to quit. Another process can end the app with a quit
//! Apple event (`osascript`, the Dock, logout); AppKit then terminates it
//! without an `ExitRequested`, so the sender is only known while AppKit asks
//! the app delegate whether it should terminate.

use std::sync::Mutex;

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel, MainThreadMarker};
use objc2_app_kit::NSApplication;

/// A process by name only: arguments can hold prompts and credentials.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestingProcess {
    pub(crate) process_id: u32,
    pub(crate) name: String,
}

type ShouldTerminate = extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize;

const MAX_ANCESTRY: usize = 12;
const SENDER_PID_ATTRIBUTE: u32 = u32::from_be_bytes(*b"spid");
const TERMINATE_NOW: usize = 1;

static REQUESTED_BY: Mutex<Vec<RequestingProcess>> = Mutex::new(Vec::new());

/// The sender of the quit request being handled, then its parents. Empty when
/// no other process asked.
pub(crate) fn requested_by() -> Vec<RequestingProcess> {
    REQUESTED_BY
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// Adds `applicationShouldTerminate:` to the event loop's app delegate, which
/// has none. It answers as AppKit does without it, so quitting is unchanged.
pub(crate) fn observe(main: MainThreadMarker) -> Result<(), &'static str> {
    let app = NSApplication::sharedApplication(main);
    let delegate = app.delegate().ok_or("the app delegate is missing")?;
    let object: &AnyObject = delegate.as_ref();
    // SAFETY: the type encoding describes `should_terminate`: an unsigned long
    // result, self, the selector and one object.
    let added = unsafe {
        class_addMethod(
            std::ptr::from_ref(object.class()).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<ShouldTerminate, Imp>(should_terminate),
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        return Err("the app delegate already answers applicationShouldTerminate:");
    }
    // AppKit reads which methods a delegate has when it is set.
    app.setDelegate(Some(&delegate));
    Ok(())
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: &AnyObject) -> usize {
    let chain = current_event_sender().map_or_else(Vec::new, process_chain);
    *REQUESTED_BY
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = chain;
    TERMINATE_NOW
}

fn current_event_sender() -> Option<u32> {
    // SAFETY: AppKit calls the delegate on the main thread; every receiver is
    // checked and the selectors match NSAppleEventManager and
    // NSAppleEventDescriptor.
    let sender: i32 = unsafe {
        let manager: Retained<AnyObject> =
            msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let event: Option<Retained<AnyObject>> = msg_send![&manager, currentAppleEvent];
        let attribute: Option<Retained<AnyObject>> =
            msg_send![&event?, attributeDescriptorForKeyword: SENDER_PID_ATTRIBUTE];
        msg_send![&attribute?, int32Value]
    };
    u32::try_from(sender).ok().filter(|pid| *pid > 0)
}

fn process_chain(sender: u32) -> Vec<RequestingProcess> {
    let mut chain = Vec::new();
    let mut next = sender;
    while next > 1 && chain.len() < MAX_ANCESTRY {
        let info = short_info(next);
        let name = executable_name(next)
            .or_else(|| info.as_ref().map(ShortProcessInfo::command))
            .filter(|name| !name.is_empty());
        chain.push(RequestingProcess {
            process_id: next,
            name: name.unwrap_or_else(|| "unknown".into()),
        });
        next = info.map_or(0, |info| info.parent);
    }
    chain
}

/// `proc_bsdshortinfo` from `<sys/proc_info.h>`. Unlike the full record, macOS
/// answers it for other users' processes, such as the root-owned `login` that
/// sits between a terminal app and its shell.
#[repr(C)]
#[derive(Default)]
struct ShortProcessInfo {
    process_id: u32,
    parent: u32,
    group: u32,
    status: u32,
    command: [u8; 16],
    flags_and_owners: [u32; 8],
}

const PROC_PIDT_SHORTBSDINFO: i32 = 13;

impl ShortProcessInfo {
    fn command(&self) -> String {
        let bytes = self.command.split(|byte| *byte == 0).next();
        String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned()
    }
}

fn short_info(process_id: u32) -> Option<ShortProcessInfo> {
    let mut info = ShortProcessInfo::default();
    let size = std::mem::size_of::<ShortProcessInfo>() as i32;
    // SAFETY: `info` is writable for `size` bytes and valid for any contents.
    let read = unsafe {
        libc::proc_pidinfo(
            i32::try_from(process_id).ok()?,
            PROC_PIDT_SHORTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    (read == size).then_some(info)
}

fn executable_name(process_id: u32) -> Option<String> {
    let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `path` is writable for the length passed with it.
    let length = unsafe {
        libc::proc_pidpath(
            i32::try_from(process_id).ok()?,
            path.as_mut_ptr().cast(),
            path.len() as u32,
        )
    };
    let path = path.get(..usize::try_from(length).ok().filter(|length| *length > 0)?)?;
    let name = path.rsplit(|byte| *byte == b'/').next()?;
    Some(String::from_utf8_lossy(name).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chain_starts_at_the_sender_and_continues_with_its_parents() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let chain = process_chain(child.id());
        child.kill().unwrap();
        child.wait().unwrap();

        assert_eq!(
            chain[0],
            RequestingProcess {
                process_id: child.id(),
                name: "sleep".into()
            }
        );
        assert_eq!(chain[1].process_id, std::process::id());
        assert!(chain.len() <= MAX_ANCESTRY);
    }

    #[test]
    fn another_users_process_still_names_its_parent() {
        let launchd = short_info(1).expect("launchd runs as root");
        assert_eq!((launchd.process_id, launchd.parent), (1, 0));
        assert_eq!(launchd.command(), "launchd");
    }
}
