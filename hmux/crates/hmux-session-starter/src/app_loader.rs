//! Loads and runs `Contents/Frameworks/libdure_app.dylib` from this executable's
//! own macOS app bundle (#4060).
//!
//! Changing this file changes the shared signed executable, which requires a
//! new signing run and a new macOS Local Network prompt for every user.

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Dynamic library inside `Dure.app/Contents/Frameworks/` holding the desktop
/// app's own code (`agent_ide_lib`).
pub const APP_LIBRARY_NAME: &str = "libdure_app.dylib";

const APP_ENTRY_SYMBOL: &CStr = c"dure_app_run";
const STARTER_SERVICE_PREFIX: &str = "io.hebbian.ade.session-starter.";
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const CF_USER_NOTIFICATION_STOP_ALERT_LEVEL: usize = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFUserNotificationDisplayAlert(
        timeout: f64,
        flags: usize,
        icon_url: *const c_void,
        sound_url: *const c_void,
        localization_url: *const c_void,
        alert_header: *const c_void,
        alert_message: *const c_void,
        default_button_title: *const c_void,
        alternate_button_title: *const c_void,
        other_button_title: *const c_void,
        response_flags: *mut usize,
    ) -> i32;
}

unsafe extern "C" {
    fn _NSGetExecutablePath(buf: *mut c_char, bufsize: *mut u32) -> i32;
}

/// Resolves `Contents/Frameworks/libdure_app.dylib` strictly from `executable`'s
/// own `.app` bundle layout (`.../Contents/MacOS/<exe>`), refusing symlinks.
pub fn bundled_library_path(executable: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(executable)
        .map_err(|error| format!("could not resolve own executable path: {error}"))?;
    let macos_dir = canonical
        .parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new("MacOS")))
        .ok_or_else(|| "executable is not inside a Contents/MacOS bundle directory".to_string())?;
    let contents_dir = macos_dir
        .parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new("Contents")))
        .ok_or_else(|| "executable is not inside a macOS app bundle".to_string())?;
    let frameworks_dir = contents_dir.join("Frameworks");
    let frameworks_meta = fs::symlink_metadata(&frameworks_dir)
        .map_err(|error| format!("bundled Frameworks directory is missing: {error}"))?;
    if !frameworks_meta.file_type().is_dir() {
        return Err("bundled Frameworks path must be a directory".to_string());
    }
    let library = frameworks_dir.join(APP_LIBRARY_NAME);
    let meta = fs::symlink_metadata(&library)
        .map_err(|error| format!("bundled app library is missing: {error}"))?;
    if !meta.file_type().is_file() {
        return Err("bundled app library must be a regular file".to_string());
    }
    Ok(library)
}

/// Loads `library` with `dlopen(RTLD_NOW | RTLD_LOCAL)` and invokes its
/// `dure_app_run` entry point.
///
/// No userspace signature check is done here: Hardened Runtime Library
/// Validation (without `disable-library-validation`) and the sealed bundle make
/// the kernel refuse any library not signed by Dure's team.
pub fn load_and_run_library(library: &Path) -> Result<(), String> {
    let c_path = CString::new(library.as_os_str().as_bytes())
        .map_err(|_| "bundled app library path contains an interior NUL byte".to_string())?;
    // SAFETY: `c_path` is a valid NUL-terminated path string.
    let handle = unsafe { libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if handle.is_null() {
        return Err(format!(
            "could not load bundled app library: {}",
            last_dlerror()
        ));
    }
    // SAFETY: `handle` is non-null from `dlopen` and `APP_ENTRY_SYMBOL` is a
    // valid NUL-terminated C string.
    let symbol = unsafe { libc::dlsym(handle, APP_ENTRY_SYMBOL.as_ptr()) };
    if symbol.is_null() {
        let message = last_dlerror();
        // SAFETY: `handle` is a live `dlopen` handle.
        unsafe { libc::dlclose(handle) };
        return Err(format!(
            "bundled app library is missing dure_app_run: {message}"
        ));
    }
    // SAFETY: `dure_app_run` is `pub extern "C" fn()` exported by `agent_ide_lib`.
    let entry: extern "C" fn() =
        unsafe { std::mem::transmute::<*mut c_void, extern "C" fn()>(symbol) };
    entry();
    Ok(())
}

/// Loads and runs Dure's bundled app library from this executable's own bundle.
/// If loading fails in an interactive app launch, shows a native macOS alert
/// telling the person that Dure is damaged and should be downloaded again.
pub fn run_bundled_app() -> ExitCode {
    let executable = match own_executable_path() {
        Ok(path) => path,
        Err(error) => {
            let _ = writeln!(io::stderr(), "dure: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result =
        bundled_library_path(&executable).and_then(|library| load_and_run_library(&library));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr(), "dure: {error}");
            if should_show_damaged_alert(&executable, std::env::args_os().nth(1).as_deref()) {
                show_damaged_app_alert();
            }
            ExitCode::FAILURE
        }
    }
}

fn own_executable_path() -> Result<PathBuf, String> {
    let mut size: u32 = 1024;
    for _ in 0..2 {
        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` has `size` writable bytes and `_NSGetExecutablePath`
        // writes a NUL-terminated path or updates `size` with the needed length.
        let rc = unsafe { _NSGetExecutablePath(buf.as_mut_ptr().cast(), &mut size) };
        if rc == 0 {
            let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return Ok(PathBuf::from(OsStr::from_bytes(&buf[..len])));
        }
        if size == 0 || size > 1024 * 1024 {
            return Err("could not determine own executable path".to_string());
        }
    }
    Err("could not determine own executable path".to_string())
}

fn last_dlerror() -> String {
    // SAFETY: `dlerror` returns a static/thread-local C string or null.
    let ptr = unsafe { libc::dlerror() };
    if ptr.is_null() {
        return "unknown loader error".to_string();
    }
    // SAFETY: `ptr` is a non-null NUL-terminated C string from `dlerror`.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn should_show_damaged_alert(executable: &Path, first_arg: Option<&OsStr>) -> bool {
    let is_starter_invocation = first_arg
        .and_then(OsStr::to_str)
        .is_some_and(|arg| arg.starts_with(STARTER_SERVICE_PREFIX));
    if is_starter_invocation {
        return false;
    }
    let Ok(canonical) = fs::canonicalize(executable) else {
        return false;
    };
    canonical
        .parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new("MacOS")))
        .and_then(Path::parent)
        .filter(|dir| dir.file_name() == Some(OsStr::new("Contents")))
        .and_then(Path::parent)
        .and_then(Path::extension)
        == Some(OsStr::new("app"))
}

fn show_damaged_app_alert() {
    struct OwnedCf(*const c_void);
    impl OwnedCf {
        fn from_str(text: &str) -> Option<Self> {
            let len = isize::try_from(text.len()).ok()?;
            // SAFETY: `text` bytes are valid UTF-8 for `len` bytes.
            let ptr = unsafe {
                CFStringCreateWithBytes(
                    std::ptr::null(),
                    text.as_ptr(),
                    len,
                    CF_STRING_ENCODING_UTF8,
                    0,
                )
            };
            (!ptr.is_null()).then_some(Self(ptr))
        }
    }
    impl Drop for OwnedCf {
        fn drop(&mut self) {
            // SAFETY: `self.0` was created by `CFStringCreateWithBytes`.
            unsafe { CFRelease(self.0) };
        }
    }

    let Some(header) = OwnedCf::from_str("Dure is damaged and can’t be opened.") else {
        return;
    };
    let Some(message) = OwnedCf::from_str("Download Dure again to replace this copy.") else {
        return;
    };
    let Some(ok) = OwnedCf::from_str("OK") else {
        return;
    };
    let mut response_flags: usize = 0;
    // SAFETY: CFString handles remain alive across the blocking alert call.
    unsafe {
        CFUserNotificationDisplayAlert(
            0.0,
            CF_USER_NOTIFICATION_STOP_ALERT_LEVEL,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            header.0,
            message.0,
            ok.0,
            std::ptr::null(),
            std::ptr::null(),
            &mut response_flags,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_regular_library_inside_own_app_bundle_and_refuses_symlinks_or_outside() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Dure.app");
        let macos = app.join("Contents/MacOS");
        let frameworks = app.join("Contents/Frameworks");
        fs::create_dir_all(&macos).unwrap();
        fs::create_dir_all(&frameworks).unwrap();
        let exe = macos.join("dure");
        fs::write(&exe, b"exe").unwrap();

        // Missing library is refused.
        assert!(bundled_library_path(&exe).is_err());

        // Regular file inside Contents/Frameworks is accepted.
        let lib = frameworks.join(APP_LIBRARY_NAME);
        fs::write(&lib, b"lib").unwrap();
        assert_eq!(
            bundled_library_path(&exe).unwrap(),
            fs::canonicalize(&lib).unwrap()
        );

        // Symlink in Contents/Frameworks is refused.
        let outside = root.path().join("outside.dylib");
        fs::write(&outside, b"outside").unwrap();
        fs::remove_file(&lib).unwrap();
        std::os::unix::fs::symlink(&outside, &lib).unwrap();
        assert!(bundled_library_path(&exe).is_err());

        // Symlinked Contents/Frameworks directory is also refused.
        let outside_dir = root.path().join("outside-frameworks");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join(APP_LIBRARY_NAME), b"lib").unwrap();
        fs::remove_dir_all(&frameworks).unwrap();
        std::os::unix::fs::symlink(&outside_dir, &frameworks).unwrap();
        assert!(bundled_library_path(&exe).is_err());

        // Executable outside Contents/MacOS is refused.
        let loose = root.path().join("dure");
        fs::write(&loose, b"exe").unwrap();
        assert!(bundled_library_path(&loose).is_err());
    }

    #[test]
    fn damaged_alert_is_suppressed_for_starter_invocations_and_non_bundle_binaries() {
        let root = tempfile::tempdir().unwrap();
        let app_exe = root.path().join("Dure.app/Contents/MacOS/dure");
        fs::create_dir_all(app_exe.parent().unwrap()).unwrap();
        fs::write(&app_exe, b"exe").unwrap();
        let loose_exe = root.path().join("dure");
        fs::write(&loose_exe, b"exe").unwrap();

        assert!(should_show_damaged_alert(&app_exe, None));
        assert!(should_show_damaged_alert(
            &app_exe,
            Some(OsStr::new("-psn_0_12345"))
        ));
        assert!(!should_show_damaged_alert(
            &app_exe,
            Some(OsStr::new("io.hebbian.ade.session-starter.abcd"))
        ));
        assert!(!should_show_damaged_alert(&loose_exe, None));
    }
}
