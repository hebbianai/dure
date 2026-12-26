//! Windows, and Linux under X11: the box's picture, of the window in front
//! under the box, or of the box's display. It is cut out of what the screen
//! shows, with the box out of that. Neither system asks for a permission.
//!
//! No window is asked to draw itself into the picture (`PrintWindow` on
//! Windows): one that stands still never answers, and one that knows nothing
//! of the display's scale draws itself small into a black picture. The screen
//! shows both as the person was looking at them.

#[cfg(any(windows, target_os = "linux"))]
use std::sync::Mutex;

#[cfg(any(windows, target_os = "linux"))]
use base64::Engine;
#[cfg(any(windows, target_os = "linux"))]
use tauri::{Runtime, WebviewWindow};

#[cfg(any(windows, target_os = "linux"))]
use super::{fit, out_of_the_way, CaptureTarget, QuickPicture, NOT_TAKEN};
#[cfg(any(windows, target_os = "linux"))]
use crate::quick_message::lock;

#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(windows)]
use self::windows as system;
#[cfg(target_os = "linux")]
use self::x11 as system;

/// A part of the screen, in physical px, from the top left of the main
/// display: a display to its left or above it has negative places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Area {
    /// The part of it that lies `within`, or none.
    fn clipped(self, within: Area) -> Option<Area> {
        let x = self.x.max(within.x);
        let y = self.y.max(within.y);
        let width = (self.x + self.width).min(within.x + within.width) - x;
        let height = (self.y + self.height).min(within.y + within.height) - y;
        (width > 0 && height > 0).then_some(Area {
            x,
            y,
            width,
            height,
        })
    }

    fn size(self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }
}

/// A window the system shows, as it lists them from the front to the back:
/// neither hidden, minimized nor on another virtual desktop. Others may cover
/// it.
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    /// Its handle.
    id: isize,
    /// The taskbar, the desktop itself, a floating palette or an overlay.
    helper: bool,
    /// The desktop's own, such as the one with its wallpaper and icons. It is a
    /// helper too.
    desktop: bool,
    /// It stays over windows the person works in, or keeps itself off the
    /// taskbar: a pinned window, or a terminal that drops down.
    aside: bool,
    /// Its frame, without the shadow and the unseen borders around it, as far
    /// as it lies on the displays.
    area: Area,
}

/// In px: a window smaller than this on either side is a sliver some app
/// keeps on screen, not what a person was looking at.
const SLIVER: i32 = 64;

/// An app's ordinary window, and more than a sliver.
fn ordinary(window: &Listed) -> bool {
    !window.helper && window.area.width >= SLIVER && window.area.height >= SLIVER
}

/// Whether the desktop's own windows cover most of the one at `at`. To show
/// the desktop, a system may put those over the apps' windows, which are then
/// neither hidden nor minimized. Each display may have one of its own.
fn behind_the_desktop(listed: &[Listed], at: usize) -> bool {
    let window = listed[at].area;
    let covered: i64 = listed[..at]
        .iter()
        .filter(|before| before.desktop)
        .filter_map(|desktop| desktop.area.clipped(window))
        .map(Area::size)
        .sum();
    2 * covered > window.size()
}

/// The window that had the front as the box came over it, and those the
/// system then listed before it: windows that stay on top, its own dialogs,
/// and, where the front brings no window forward, any other.
#[derive(Debug, Default)]
struct Noted {
    id: isize,
    before: Vec<isize>,
}

impl Noted {
    /// `front`: the window that has the front as the box comes, of the
    /// windows `listed` then. None where it is the box's `own`: a box that is
    /// asked for again keeps what it came over.
    #[cfg(any(windows, target_os = "linux", test))]
    fn now(front: isize, own: isize, listed: &[Listed]) -> Option<Self> {
        let before = listed.iter().map(|window| window.id);
        (front != own).then(|| Self {
            id: front,
            before: before.take_while(|id| *id != front).collect(),
        })
    }
}

/// The window a person would call the one in front: the one they were in as
/// the box came, unless it is gone or another has come before it since, as
/// when they go to one while the box's file picker is open. One that stays
/// aside and comes by itself is none they went to. Else it is the first
/// ordinary one that does not stay aside. None that the shown desktop covers
/// is in front.
fn in_front<'a>(listed: &'a [Listed], noted: &Noted) -> Option<&'a Listed> {
    let ordinary: Vec<&Listed> = listed
        .iter()
        .enumerate()
        .filter(|(at, window)| ordinary(window) && !behind_the_desktop(listed, *at))
        .map(|(_, window)| window)
        .collect();
    let still = ordinary
        .iter()
        .take_while(|window| {
            window.id == noted.id || window.aside || noted.before.contains(&window.id)
        })
        .find(|window| window.id == noted.id);
    still
        .or_else(|| ordinary.iter().find(|window| !window.aside))
        .copied()
}

/// An app's name for the person: how its program describes itself, else the
/// program file's own name.
#[cfg(any(windows, test))]
fn app_name(described: Option<&str>, file: &str) -> String {
    match described.map(str::trim) {
        Some(described) if !described.is_empty() => described.to_owned(),
        _ => {
            let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
            let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
            stem.trim().to_owned()
        }
    }
}

/// A picture's pixels: a byte each of red, green and blue, row after row.
#[derive(Clone, Debug, PartialEq)]
struct Pixels {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Pixels {
    /// From the way the system hands them over: blue, green, red, and a byte
    /// that means nothing.
    #[cfg(any(windows, test))]
    fn from_bgrx(width: usize, height: usize, bgrx: &[u8]) -> Self {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for pixel in bgrx.chunks_exact(4) {
            rgb.extend([pixel[2], pixel[1], pixel[0]]);
        }
        Self { width, height, rgb }
    }

    /// The `part` of what these pixels show of `whole`, or none where that
    /// does not hold it.
    #[cfg(any(target_os = "linux", test))]
    fn part(&self, whole: Area, part: Area) -> Option<Self> {
        let size = (whole.width as usize, whole.height as usize);
        if part.clipped(whole) != Some(part) || size != (self.width, self.height) {
            return None;
        }
        let (left, top) = ((part.x - whole.x) as usize, (part.y - whole.y) as usize);
        let (width, height) = (part.width as usize, part.height as usize);
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in top..top + height {
            let first = (y * self.width + left) * 3;
            rgb.extend(self.rgb.get(first..first + width * 3)?);
        }
        Some(Self { width, height, rgb })
    }

    /// Half as wide and as high, each pixel the mean of the four it stands
    /// for. An odd last row or column is left out.
    fn halved(&self) -> Self {
        let (width, height) = (self.width / 2, self.height / 2);
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let first = (y * 2 * self.width + x * 2) * 3;
                let below = first + self.width * 3;
                for colour in 0..3 {
                    let sum: u16 = [first, first + 3, below, below + 3]
                        .into_iter()
                        .map(|at| u16::from(self.rgb[at + colour]))
                        .sum();
                    rgb.push(((sum + 2) / 4) as u8);
                }
            }
        }
        Self { width, height, rgb }
    }

    fn png(&self) -> Result<Vec<u8>, String> {
        let failed = |error: png::EncodingError| format!("png_failed: {error}");
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&self.rgb).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(file)
    }
}

#[cfg(any(windows, target_os = "linux"))]
static NOTED: Mutex<Noted> = Mutex::new(Noted {
    id: 0,
    before: Vec::new(),
});

/// Notes the window in front, as the box is about to come over it.
#[cfg(all(any(windows, target_os = "linux"), not(test)))]
pub(in crate::quick_message) fn note_front<R: Runtime>(window: &WebviewWindow<R>) {
    let Ok(own) = handle(window) else {
        return;
    };
    let (front, listed) = system::front(own).unwrap_or_default();
    if let Some(noted) = Noted::now(front, own, &listed) {
        *lock(&NOTED) = noted;
    }
}

#[cfg(windows)]
fn handle<R: Runtime>(window: &WebviewWindow<R>) -> Result<isize, String> {
    window
        .hwnd()
        .map(|handle| handle.0 as isize)
        .map_err(|error| format!("window_handle_failed: {error}"))
}

#[cfg(target_os = "linux")]
fn handle<R: Runtime>(window: &WebviewWindow<R>) -> Result<isize, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xlib(handle)) if handle.window != 0 => Ok(handle.window as isize),
        Ok(_) => Err("window_handle_failed: no X11 window".to_owned()),
        Err(error) => Err(format!("window_handle_failed: {error}")),
    }
}

/// What a press would take now. None where no picture can be taken: a Windows
/// too old to leave the box out of one, and Linux under Wayland.
#[cfg(any(windows, target_os = "linux"))]
pub(super) fn target<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<Option<CaptureTarget>, String> {
    if !system::takes_pictures() {
        return Ok(None);
    }
    let windows = system::listed(handle(window)?)?;
    let front = in_front(&windows, &lock(&NOTED));
    Ok(Some(match front {
        Some(front) => CaptureTarget::window(&system::app(front.id)),
        None => CaptureTarget::Screen,
    }))
}

/// The box's display, and how many of its px make a point.
#[cfg(any(windows, target_os = "linux"))]
fn display<R: Runtime>(window: &WebviewWindow<R>) -> Result<(Area, f64), String> {
    let monitor = window
        .current_monitor()
        .map_err(|error| format!("monitor_failed: {error}"))?
        .ok_or_else(|| "monitor_missing".to_owned())?;
    let (at, size) = (monitor.position(), monitor.size());
    let area = Area {
        x: at.x,
        y: at.y,
        width: size.width as i32,
        height: size.height as i32,
    };
    Ok((area, monitor.scale_factor()))
}

/// How many px make a point where the middle of `area` is.
#[cfg(any(windows, target_os = "linux"))]
fn scale_at<R: Runtime>(window: &WebviewWindow<R>, area: Area) -> f64 {
    let x = f64::from(area.x) + f64::from(area.width) / 2.0;
    let y = f64::from(area.y) + f64::from(area.height) / 2.0;
    window
        .monitor_from_point(x, y)
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor())
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn take<R: Runtime>(window: &WebviewWindow<R>) -> Result<QuickPicture, String> {
    if !system::takes_pictures() {
        return Err(NOT_TAKEN.to_owned());
    }
    // One at a time: the box one picture has put back would be in another.
    static TAKING: Mutex<()> = Mutex::new(());
    let _taking = lock(&TAKING);
    let own = handle(window)?;
    let windows = system::listed(own)?;
    let front = in_front(&windows, &lock(&NOTED));
    let (of, area, scale) = match front {
        Some(front) => {
            let of = CaptureTarget::window(&system::app(front.id));
            (of, front.area, scale_at(window, front.area))
        }
        None => {
            let (area, scale) = display(window)?;
            (CaptureTarget::Screen, area, scale)
        }
    };
    let own = system::Own::new(own)?;
    let shown = out_of_the_way(|| own.away(), || own.shown(area), || own.back())?;
    // Only now, with the box back: a large picture takes a while from here.
    let pixels = shown.pixels()?;
    let long = f64::from(area.width.max(area.height));
    let pixels = match fit(area.width.into(), area.height.into(), long / scale) {
        Some(_) => pixels.halved(),
        None => pixels,
    };
    Ok(QuickPicture {
        png_b64: base64::engine::general_purpose::STANDARD.encode(pixels.png()?),
        width: pixels.width as i64,
        height: pixels.height as i64,
        of,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, width: i32, height: i32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    fn listed(id: isize) -> Listed {
        Listed {
            id,
            helper: false,
            desktop: false,
            aside: false,
            area: area(140, 110, 900, 640),
        }
    }

    fn desktop(id: isize, area: Area) -> Listed {
        Listed {
            helper: true,
            desktop: true,
            area,
            ..listed(id)
        }
    }

    fn noted(id: isize, before: &[isize]) -> Noted {
        Noted {
            id,
            before: before.to_vec(),
        }
    }

    #[test]
    fn the_window_in_front_is_the_one_the_person_was_in() {
        let taskbar = Listed {
            helper: true,
            aside: true,
            area: area(0, 1032, 1920, 48),
            ..listed(1)
        };
        // A window the person pinned over all others, and works beside.
        let pinned = Listed {
            aside: true,
            ..listed(2)
        };
        let sliver = Listed {
            area: area(0, 0, 1920, 4),
            ..listed(3)
        };
        let (front, behind) = (listed(4), listed(5));
        let desktop = desktop(6, area(0, 0, 1920, 1080));
        let all = [
            taskbar.clone(),
            pinned.clone(),
            sliver.clone(),
            front.clone(),
            behind.clone(),
            desktop.clone(),
        ];
        assert_eq!(in_front(&all, &noted(4, &[1, 2, 3])), Some(&front));
        // Working in the pinned one, or in one that covers the display and
        // stays on top, such as a presentation: that is the one.
        assert_eq!(in_front(&all, &noted(2, &[1])), Some(&pinned));
        // Nothing noted, one gone since, or the taskbar, whose tray menu
        // opened the box: the first ordinary one that does not stay aside.
        for id in [0, 99, 1, 3, 6] {
            assert_eq!(in_front(&all, &noted(id, &[])), Some(&front), "{id}");
        }
        // Nothing but the desktop and what floats over it: the display.
        let none = [taskbar, pinned, sliver, desktop];
        assert_eq!(in_front(&none, &noted(0, &[])), None);
        assert_eq!(in_front(&[], &noted(4, &[])), None);
    }

    #[test]
    fn a_window_behind_the_shown_desktop_is_not_the_one_in_front() {
        let left = desktop(1, area(-1920, 200, 1920, 1080));
        let main = desktop(2, area(0, 0, 2560, 1440));
        // One window on the main display, and one half on each.
        let (app, across) = (
            listed(3),
            Listed {
                area: area(-750, 250, 1500, 700),
                ..listed(4)
            },
        );
        // The desktop shown: nothing is in front, whether the person was in
        // the desktop or, as the box came, still in one of the windows.
        let shown = [left.clone(), main.clone(), app.clone(), across.clone()];
        for id in [1, 2, 3, 4] {
            assert_eq!(in_front(&shown, &noted(id, &[])), None, "{id}");
        }
        // A window opened since; and one display's desktop alone.
        let new = [listed(5), left.clone(), main.clone(), app.clone()];
        assert_eq!(in_front(&new, &noted(5, &[])), Some(&new[0]));
        let elsewhere = [left.clone(), app.clone(), main.clone()];
        assert_eq!(in_front(&elsewhere, &noted(1, &[])), Some(&app));
        // In its usual place, or no more than a clock that a program puts on
        // the desktop: the window is in front.
        let clock = desktop(6, area(200, 150, 300, 200));
        let usual = [clock, across.clone(), app, left, main];
        assert_eq!(in_front(&usual, &noted(4, &[])), Some(&across));
    }

    #[test]
    fn as_the_box_comes_the_window_in_front_is_noted_with_those_listed_before_it() {
        let all = [listed(7), listed(2), listed(4), listed(5)];
        let now = |front, own| Noted::now(front, own, &all).map(|it| (it.id, it.before));
        assert_eq!(now(4, 9), Some((4, vec![7, 2])));
        assert_eq!(now(7, 9), Some((7, vec![])));
        // One the system does not list, such as none at all: every other one
        // was there before.
        assert_eq!(now(0, 9), Some((0, vec![7, 2, 4, 5])));
        // The box asked for again while it has the front.
        assert_eq!(now(9, 9), None);
        // Its dialog was open over the window as the box came, so it is not
        // where the person has gone since.
        let noted = Noted::now(4, 9, &all).unwrap();
        assert_eq!(in_front(&all, &noted), Some(&all[2]));
    }

    #[test]
    fn the_person_was_in_a_window_that_others_were_listed_before() {
        // Its own dialog, open over it while they work in the window; two
        // beside each other, where the system lists them by their place; a
        // window they work in without bringing it forward.
        let (before, was_in, behind) = (listed(7), listed(4), listed(5));
        let all = [before.clone(), was_in.clone(), behind.clone()];
        assert_eq!(in_front(&all, &noted(4, &[7])), Some(&was_in));
        // They were in the first one.
        assert_eq!(in_front(&all, &noted(7, &[])), Some(&before));
        // They have gone to another since: it came before the one they were
        // in, and before what was listed before that.
        let since = [behind.clone(), before.clone(), was_in.clone()];
        assert_eq!(in_front(&since, &noted(4, &[7])), Some(&behind));
        let since = [before, behind.clone(), was_in.clone()];
        assert_eq!(in_front(&since, &noted(4, &[])), Some(&since[0]));
        // A helper that came since is no window they went to.
        let tip = Listed {
            helper: true,
            ..listed(8)
        };
        let all = [tip, was_in.clone(), behind.clone()];
        assert_eq!(in_front(&all, &noted(4, &[])), Some(&was_in));
        // Nor is a pinned one that opened by itself, whether they were in an
        // ordinary window or in a pinned one.
        let pinned = |id| Listed {
            aside: true,
            ..listed(id)
        };
        let all = [pinned(9), was_in.clone(), behind.clone()];
        assert_eq!(in_front(&all, &noted(4, &[])), Some(&was_in));
        let all = [pinned(9), pinned(2), behind];
        assert_eq!(in_front(&all, &noted(2, &[])), Some(&pinned(2)));
    }

    #[test]
    fn a_window_past_the_edge_gives_the_part_the_screen_shows() {
        // Two displays, the second to the left of the main one.
        let screen = area(-1920, 0, 3840, 1080);
        let whole = area(140, 110, 900, 640);
        assert_eq!(whole.clipped(screen), Some(whole));
        assert_eq!(
            area(-300, 110, 900, 640).clipped(screen),
            Some(area(-300, 110, 900, 640))
        );
        assert_eq!(
            area(1527, 700, 746, 513).clipped(screen),
            Some(area(1527, 700, 393, 380))
        );
        assert_eq!(
            area(-2000, -8, 500, 400).clipped(screen),
            Some(area(-1920, 0, 420, 392))
        );
        assert_eq!(area(1920, 0, 500, 400).clipped(screen), None);
    }

    #[test]
    fn an_app_is_named_as_it_describes_itself_else_by_its_file() {
        let file = r"C:\Program Files\Tables\timetable.exe";
        assert_eq!(app_name(Some("Timetable"), file), "Timetable");
        assert_eq!(app_name(Some(" "), file), "timetable");
        assert_eq!(app_name(None, file), "timetable");
        assert_eq!(app_name(None, "agent"), "agent");
        assert_eq!(app_name(None, ""), "");
    }

    #[test]
    fn a_halved_picture_is_the_mean_of_each_four_pixels() {
        let row = |values: [u8; 5]| values.into_iter().flat_map(|value| [value, 0, 255, 77]);
        // Five by three: the last column and row stand for nothing whole.
        let bgrx: Vec<u8> = row([0, 100, 10, 10, 9])
            .chain(row([100, 200, 10, 11, 9]))
            .chain(row([1, 2, 3, 4, 5]))
            .collect();
        let whole = Pixels::from_bgrx(5, 3, &bgrx);
        assert_eq!(whole.rgb[..6], [255, 0, 0, 255, 0, 100]);
        assert_eq!(whole.rgb.len(), 45);
        assert_eq!(
            whole.halved(),
            Pixels {
                width: 2,
                height: 1,
                rgb: vec![255, 0, 100, 255, 0, 10],
            }
        );
    }

    #[test]
    fn a_part_is_cut_out_where_it_lies() {
        // Four by three, each pixel its own number.
        let whole = Pixels {
            width: 4,
            height: 3,
            rgb: (0..12).flat_map(|pixel| [pixel; 3]).collect(),
        };
        let at = area(-10, 20, 4, 3);
        assert_eq!(whole.part(at, at).as_ref(), Some(&whole));
        assert_eq!(
            whole.part(at, area(-9, 21, 2, 2)),
            Some(Pixels {
                width: 2,
                height: 2,
                rgb: [5, 6, 9, 10]
                    .into_iter()
                    .flat_map(|pixel| [pixel; 3])
                    .collect(),
            })
        );
        // It is not all in there: past a side, or below a low window.
        for part in [
            area(-11, 20, 2, 2),
            area(-10, 19, 2, 2),
            area(-7, 20, 2, 2),
            area(-10, 22, 2, 2),
            area(-10, 40, 2, 2),
            area(-10, 20, 0, 2),
        ] {
            assert_eq!(whole.part(at, part), None, "{part:?}");
        }
        // The pixels are of another place.
        assert_eq!(whole.part(area(-10, 20, 5, 3), at), None);
    }

    #[test]
    fn the_file_holds_the_same_pixels() {
        let pixels = Pixels {
            width: 2,
            height: 2,
            rgb: vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 8, 7],
        };
        let file = pixels.png().unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file))
            .read_info()
            .unwrap();
        let mut read = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut read).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(read, pixels.rgb);
    }
}
