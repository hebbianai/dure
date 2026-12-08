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
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// A process by name only: arguments can hold prompts and credentials.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestingProcess {
    process_id: u32,
    name: String,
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

fn process_chain(process_id: u32) -> Vec<RequestingProcess> {
    let mut system = System::new().ok();
    let mut chain = Vec::new();
    let mut next = Some(Pid::from_u32(process_id));
    while let Some(pid) = next.filter(|pid| pid.as_u32() > 1 && chain.len() < MAX_ANCESTRY) {
        let process = system.as_mut().and_then(|system| {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                false,
                ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
            );
            system.process(pid)
        });
        let name = process.map(|process| {
            let executable = process.exe().and_then(|path| path.file_name());
            executable
                .unwrap_or(process.name())
                .to_string_lossy()
                .into_owned()
        });
        next = process.and_then(|process| process.parent());
        chain.push(RequestingProcess {
            process_id: pid.as_u32(),
            name: name.unwrap_or_else(|| "unknown".into()),
        });
    }
    chain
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
}
