//! What the box's picture asks of Windows: the windows a person sees, the
//! name of the app a window is of, and the screen's pixels.

use std::ffi::c_void;

use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
    SRCCOPY,
};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetWindowDisplayAffinity, GWL_EXSTYLE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_DISPLAY_AFFINITY, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};

use super::{app_name, Area, Listed, Pixels};

/// What the screen showed in a place, as the system hands it over.
pub(super) struct Shown {
    width: usize,
    height: usize,
    bgrx: Vec<u8>,
}

impl Shown {
    pub(super) fn pixels(&self) -> Result<Pixels, String> {
        Ok(Pixels::from_bgrx(self.width, self.height, &self.bgrx))
    }
}

/// Windows 10 2004, the first that leaves a window out of what the screen
/// shows. An older one draws a black patch in its place.
const LEAVES_WINDOWS_OUT: u32 = 19041;

pub(super) fn takes_pictures() -> bool {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the system fills in the structure, which says its own size.
    let read = unsafe { RtlGetVersion(&raw mut version) };
    read.is_ok() && version.dwBuildNumber >= LEAVES_WINDOWS_OUT
}

fn window(id: isize) -> HWND {
    HWND(id as *mut c_void)
}

/// The window that has the front, or 0, and the windows a person sees.
#[cfg(not(test))]
pub(super) fn front(own: isize) -> Result<(isize, Vec<Listed>), String> {
    // SAFETY: asks for a handle, which may be none.
    let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    Ok((front.0 as isize, listed(own)?))
}

/// The windows a person sees, from the front to the back, without `own`.
pub(super) fn listed(own: isize) -> Result<Vec<Listed>, String> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: the list below, which outlives the call that hands it here.
        unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
        true.into()
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: `add` runs only during this call. One cut short leaves the
    // windows it had come to.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut windows as isize)) };
    let screen = screen();
    Ok(windows
        .into_iter()
        .filter(|window| window.0 as isize != own)
        .filter_map(|window| seen(window, screen))
        .collect())
}

/// One of the system's own facts about a window, as `T` lies in memory.
fn fact<T: Default>(window: HWND, which: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: the system writes at most the size it is told.
    unsafe {
        DwmGetWindowAttribute(
            window,
            which,
            (&raw mut value).cast::<c_void>(),
            size_of::<T>() as u32,
        )
    }
    .ok()?;
    Some(value)
}

/// Window `window` as far as it shows on the `screen`, or none where it does
/// not.
fn seen(window: HWND, screen: Area) -> Option<Listed> {
    // SAFETY: questions about a window that may be gone, which then answer no.
    let shows = unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() };
    // Cloaked: on another virtual desktop, or an app the system has put to
    // rest. It counts as visible all the same.
    if !shows || fact::<u32>(window, DWMWA_CLOAKED).is_some_and(|cloaked| cloaked != 0) {
        return None;
    }
    let frame = fact::<RECT>(window, DWMWA_EXTENDED_FRAME_BOUNDS).or_else(|| {
        let mut outer = RECT::default();
        // SAFETY: the system fills in the rectangle.
        unsafe { GetWindowRect(window, &raw mut outer) }.ok()?;
        Some(outer)
    })?;
    // SAFETY: a question, as above.
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    // The desktop's window. As the person has the desktop shown, it comes in
    // front of the apps' windows, or a `WorkerW` does so in its place.
    let desktop = matches!(class(window).as_str(), "Progman" | "WorkerW");
    Some(Listed {
        id: window.0 as isize,
        helper: style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 || desktop,
        desktop,
        aside: style & WS_EX_TOPMOST.0 != 0,
        area: Area {
            x: frame.left,
            y: frame.top,
            width: frame.right - frame.left,
            height: frame.bottom - frame.top,
        }
        .clipped(screen)?,
    })
}

/// What the system answers in words: `ask` writes them into the buffer and
/// says how long they are.
fn words(ask: impl Fn(&mut [u16]) -> i32) -> String {
    let mut text = [0u16; 256];
    let length = usize::try_from(ask(&mut text)).unwrap_or(0);
    String::from_utf16_lossy(&text[..length.min(text.len())])
}

/// The name its program gave the kind of window that `window` is.
fn class(window: HWND) -> String {
    // SAFETY: the system writes at most the buffer it is given.
    words(|text| unsafe { GetClassNameW(window, text) })
}

fn title(window: HWND) -> String {
    // SAFETY: as above. Another program's title comes from the system, which
    // does not ask that program.
    words(|text| unsafe { GetWindowTextW(window, text) })
}

/// The name of the app window `id` is of, or empty where none is known.
pub(super) fn app(id: isize) -> String {
    let window = window(id);
    match class(window).as_str() {
        // A Store app's window is held by a program of the system's own,
        // the same for all of them. Its title names the app.
        "ApplicationFrameWindow" => title(window),
        // The system's stand-in for the window of an app that stands still.
        "Ghost" => String::new(),
        _ => program(window).map_or_else(String::new, |path| {
            let file = String::from_utf16_lossy(&path);
            let described = if far(&path) { None } else { described(&path) };
            app_name(described.as_deref(), file.trim_end_matches('\0'))
        }),
    }
}

/// The file of the program a window belongs to, with a 0 at its end.
fn program(window: HWND) -> Option<Vec<u16>> {
    let mut id = 0u32;
    // SAFETY: the system writes the number; the handle is closed below.
    let process = unsafe {
        GetWindowThreadProcessId(window, Some(&raw mut id));
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id)
    }
    .ok()?;
    let mut path = vec![0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the system writes at most `length` units, and says how many
    // came before the 0 it ends them with.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut length,
        )
    };
    // SAFETY: opened above, and used no more.
    let _ = unsafe { CloseHandle(process) };
    read.ok()?;
    path.truncate(length as usize);
    path.push(0);
    Some(path)
}

/// Whether a file lies on another computer, by its path, which ends with a 0.
/// Reading one there can take long, and the box asks for an app's name on the
/// thread that draws the app's windows.
fn far(path: &[u16]) -> bool {
    /// `DRIVE_REMOTE`.
    const REMOTE: u32 = 4;
    let [first, second, ..] = path else {
        return false;
    };
    let slash = u16::from(b'\\');
    if (*first, *second) == (slash, slash) {
        return true;
    }
    let drive = [*first, *second, slash, 0];
    // SAFETY: the path of a drive's top folder, which ends with a 0.
    unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) == REMOTE }
}

/// How a program's file describes it, in the person's language where the
/// system has it. `path` ends with a 0.
fn described(path: &[u16]) -> Option<String> {
    let file = PCWSTR(path.as_ptr());
    // SAFETY: `path` ends with a 0; the block is as large as the system said.
    let block = unsafe {
        let size = GetFileVersionInfoSizeW(file, None);
        if size == 0 {
            return None;
        }
        // Read as pairs of bytes below, so not a block of single ones.
        let mut block = vec![0u32; size.div_ceil(4) as usize];
        GetFileVersionInfoW(file, None, size, block.as_mut_ptr().cast::<c_void>()).ok()?;
        block
    };
    // Its languages, each with the code page its words are kept under. A
    // file that names none keeps them, as a rule, under US English.
    let named = value(&block, r"\VarFileInfo\Translation", 2);
    let languages = named
        .iter()
        .flat_map(|named| named.chunks_exact(2))
        .map(|pair| (pair[0], pair[1]))
        .chain([(0x0409, 0x04b0), (0x0409, 0x04e4)]);
    languages
        .filter_map(|(language, page)| {
            let at = format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription");
            let words = value(&block, &at, 1)?;
            let words = words.split(|unit| *unit == 0).next()?;
            Some(String::from_utf16_lossy(words))
        })
        .find(|words| !words.trim().is_empty())
}

/// What a file's version block holds at `at`, in units of two bytes. `bytes`:
/// how many bytes the system counts as one of what it says is there: words
/// are counted in units, anything else in bytes.
fn value<'a>(block: &'a [u32], at: &str, bytes: usize) -> Option<&'a [u16]> {
    let at: Vec<u16> = at.encode_utf16().chain([0]).collect();
    let mut found: *mut c_void = std::ptr::null_mut();
    let mut length = 0u32;
    // SAFETY: a block the system filled in; it answers with a place in it.
    let there = unsafe {
        VerQueryValueW(
            block.as_ptr().cast::<c_void>(),
            PCWSTR(at.as_ptr()),
            &raw mut found,
            &raw mut length,
        )
    };
    let units = length as usize / bytes;
    if !there.as_bool() || found.is_null() || units == 0 {
        return None;
    }
    let whole = block.as_ptr_range();
    let from = found.cast::<u16>().cast_const();
    let end = from.wrapping_add(units);
    let inside = from >= whole.start.cast::<u16>() && end <= whole.end.cast::<u16>();
    if !inside || !from.is_aligned() {
        return None;
    }
    // SAFETY: `units` units inside `block`, at an even place.
    Some(unsafe { std::slice::from_raw_parts(from, units) })
}

/// All the displays together.
fn screen() -> Area {
    // SAFETY: four numbers of the system's.
    let read = |which| unsafe { GetSystemMetrics(which) };
    Area {
        x: read(SM_XVIRTUALSCREEN),
        y: read(SM_YVIRTUALSCREEN),
        width: read(SM_CXVIRTUALSCREEN),
        height: read(SM_CYVIRTUALSCREEN),
    }
}

/// This app's window that a picture leaves out. The person sees it all the
/// while.
pub(super) struct Own(HWND);

impl Own {
    pub(super) fn new(id: isize) -> Result<Self, String> {
        Ok(Self(window(id)))
    }

    /// Out of what the screen's pixels show, once this answers.
    pub(super) fn away(&self) -> Result<(), String> {
        self.left(WDA_EXCLUDEFROMCAPTURE)?;
        // Each waits until the system has next drawn the screen. The first
        // drawing may have been under way before the window was left out.
        for _ in 0..2 {
            // SAFETY: waits, and touches nothing.
            unsafe { DwmFlush() }.map_err(|error| format!("window_left_in: {error}"))?;
        }
        Ok(())
    }

    pub(super) fn back(&self) -> Result<(), String> {
        self.left(WDA_NONE)
    }

    /// What the screen shows in `area`, which lies on it.
    pub(super) fn shown(&self, area: Area) -> Result<Shown, String> {
        shown(area)
    }

    fn left(&self, how: WINDOW_DISPLAY_AFFINITY) -> Result<(), String> {
        // SAFETY: a window of this app's own.
        unsafe { SetWindowDisplayAffinity(self.0, how) }
            .map_err(|error| format!("window_left_in: {error}"))
    }
}

struct Screen(HDC);

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: got from `GetDC`, and used no more.
        unsafe { ReleaseDC(None, self.0) };
    }
}

struct Canvas(HDC);

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: got from `CreateCompatibleDC`, and used no more.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: got from `CreateDIBSection`, and no longer in a canvas.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// What the screen shows in `area`, which lies on it.
fn shown(area: Area) -> Result<Shown, String> {
    let failed = |error: windows::core::Error| format!("screen_copy_failed: {error}");
    let last = || failed(windows::core::Error::from_thread());
    let (width, height) = (area.width as usize, area.height as usize);
    // SAFETY: each is freed as its holder goes, the last one made first.
    let screen = Screen(unsafe { GetDC(None) });
    if screen.0.is_invalid() {
        return Err(last());
    }
    let canvas = Canvas(unsafe { CreateCompatibleDC(Some(screen.0)) });
    if canvas.0.is_invalid() {
        return Err(last());
    }
    let shape = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: area.width,
            // Less than 0: its first row is the top one.
            biHeight: -area.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: the system makes room for `width * height` pixels of 4 bytes
    // and says where; the room goes with the bitmap.
    let bitmap = unsafe {
        CreateDIBSection(
            Some(screen.0),
            &raw const shape,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        )
    }
    .map(Bitmap)
    .map_err(failed)?;
    if bits.is_null() {
        return Err(last());
    }
    // SAFETY: all three made above. The bitmap leaves the canvas before
    // either goes, and the copy is done before its bytes are read.
    let copied = unsafe {
        let before = SelectObject(canvas.0, bitmap.0.into());
        let copied = BitBlt(
            canvas.0,
            0,
            0,
            area.width,
            area.height,
            Some(screen.0),
            area.x,
            area.y,
            SRCCOPY,
        );
        let _ = GdiFlush();
        SelectObject(canvas.0, before);
        copied
    };
    copied.map_err(failed)?;
    // SAFETY: the room the system made, filled in, while the bitmap lives.
    let bgrx = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), width * height * 4) };
    Ok(Shown {
        width,
        height,
        bgrx: bgrx.to_vec(),
    })
}
