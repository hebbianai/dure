//! Windows: the box's picture, of the window in front under the box, or of
//! the box's display. It is cut out of what the screen shows,
//! with the box left out of that by the system: the box stays where the
//! person sees it. The system asks nobody's permission for this.
//!
//! No window is asked to draw itself into the picture (`PrintWindow`): one
//! that stands still never answers, and one that knows nothing of the
//! display's scale draws itself small into a black picture. The screen shows
//! both as the person was looking at them.

#[cfg(windows)]
use std::sync::atomic::{AtomicIsize, Ordering};
#[cfg(windows)]
use std::sync::Mutex;

#[cfg(windows)]
use base64::Engine;
#[cfg(windows)]
use tauri::{Runtime, WebviewWindow};

#[cfg(windows)]
use super::{fit, out_of_the_way, CaptureTarget, QuickPicture, NOT_TAKEN};
#[cfg(windows)]
use crate::quick_message::lock;

#[cfg(windows)]
mod system;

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
}

/// A window a person can see, as the system lists them from the front to the
/// back: neither hidden, minimized nor on another virtual desktop.
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    /// Its handle.
    id: isize,
    /// The handles of the windows it is a dialog of: its owner, that one's
    /// owner, and so on. None for a window of its own.
    owners: Vec<isize>,
    /// The taskbar, the desktop itself, a floating palette or an overlay: the
    /// taskbar lists no such window.
    helper: bool,
    /// It stays over windows the person works in.
    on_top: bool,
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

/// The window a person would call the one in front: the first ordinary one.
/// One that stays on top is in front whatever the person works in, so it
/// counts only where they were in it as the box came (`noted`). An app's
/// dialog is in front of its window even while the person works in that
/// window: then it is the window they were in.
fn in_front(listed: &[Listed], noted: isize) -> Option<&Listed> {
    let ordinary = || listed.iter().filter(|window| ordinary(window));
    let first = ordinary().find(|window| !window.on_top || window.id == noted)?;
    ordinary()
        .find(|window| window.id == noted && first.owners.contains(&noted))
        .or(Some(first))
}

/// An app's name for the person: how its program describes itself, else the
/// program file's own name.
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
#[derive(Debug, PartialEq)]
struct Pixels {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Pixels {
    /// From the way the system hands them over: blue, green, red, and a byte
    /// that means nothing.
    fn from_bgrx(width: usize, height: usize, bgrx: &[u8]) -> Self {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for pixel in bgrx.chunks_exact(4) {
            rgb.extend([pixel[2], pixel[1], pixel[0]]);
        }
        Self { width, height, rgb }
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

/// The window that had the front when the box last came over it, or 0.
#[cfg(windows)]
static NOTED: AtomicIsize = AtomicIsize::new(0);

/// Notes the window in front, as the box is about to come over it. The box
/// itself is none: one that is asked for again keeps what it came over.
#[cfg(all(windows, not(test)))]
pub(in crate::quick_message) fn note_front<R: Runtime>(window: &WebviewWindow<R>) {
    let front = system::foreground();
    if handle(window).is_ok_and(|own| own != front) {
        NOTED.store(front, Ordering::Relaxed);
    }
}

#[cfg(windows)]
fn handle<R: Runtime>(window: &WebviewWindow<R>) -> Result<isize, String> {
    window
        .hwnd()
        .map(|handle| handle.0 as isize)
        .map_err(|error| format!("window_handle_failed: {error}"))
}

/// What a press would take now. None where the system is too old to leave the
/// box out of a picture of the screen.
#[cfg(windows)]
pub(super) fn target<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<Option<CaptureTarget>, String> {
    if !system::leaves_windows_out() {
        return Ok(None);
    }
    let windows = system::listed(handle(window)?);
    Ok(Some(
        match in_front(&windows, NOTED.load(Ordering::Relaxed)) {
            Some(front) => CaptureTarget::Window {
                app: system::app(front.id),
            },
            None => CaptureTarget::Screen,
        },
    ))
}

/// The box's display, and how many of its px make a point.
#[cfg(windows)]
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
#[cfg(windows)]
fn scale_at<R: Runtime>(window: &WebviewWindow<R>, area: Area) -> f64 {
    let x = f64::from(area.x) + f64::from(area.width) / 2.0;
    let y = f64::from(area.y) + f64::from(area.height) / 2.0;
    window
        .monitor_from_point(x, y)
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor())
}

#[cfg(windows)]
pub(super) fn take<R: Runtime>(window: &WebviewWindow<R>) -> Result<QuickPicture, String> {
    if !system::leaves_windows_out() {
        return Err(NOT_TAKEN.to_owned());
    }
    // One at a time: the box one picture has put back would be in another.
    static TAKING: Mutex<()> = Mutex::new(());
    let _taking = lock(&TAKING);
    let own = handle(window)?;
    let windows = system::listed(own);
    let (of, area, scale) = match in_front(&windows, NOTED.load(Ordering::Relaxed)) {
        Some(front) => {
            let of = CaptureTarget::Window {
                app: system::app(front.id),
            };
            (of, front.area, scale_at(window, front.area))
        }
        None => {
            let (area, scale) = display(window)?;
            (CaptureTarget::Screen, area, scale)
        }
    };
    let pixels = out_of_the_way(
        || system::leave_out(own, true),
        || system::pixels(area),
        || system::leave_out(own, false),
    )?;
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
            owners: Vec::new(),
            helper: false,
            on_top: false,
            area: area(140, 110, 900, 640),
        }
    }

    #[test]
    fn the_window_in_front_is_the_one_the_person_was_in() {
        let taskbar = Listed {
            helper: true,
            on_top: true,
            area: area(0, 1032, 1920, 48),
            ..listed(1)
        };
        // A window the person pinned over all others, and works beside.
        let pinned = Listed {
            on_top: true,
            ..listed(2)
        };
        let sliver = Listed {
            area: area(0, 0, 1920, 4),
            ..listed(3)
        };
        let (front, behind) = (listed(4), listed(5));
        let desktop = Listed {
            helper: true,
            area: area(0, 0, 1920, 1080),
            ..listed(6)
        };
        let all = [
            taskbar.clone(),
            pinned.clone(),
            sliver.clone(),
            front.clone(),
            behind,
            desktop.clone(),
        ];
        assert_eq!(in_front(&all, 4), Some(&front));
        // The person has gone to another window since, as they can while the
        // box's file picker is open: the one they went to, now the first.
        assert_eq!(in_front(&all, 5), Some(&front));
        // Working in the pinned one, or in one that covers the display and
        // stays on top, such as a presentation: that is the one.
        assert_eq!(in_front(&all, 2), Some(&pinned));

        // Nothing noted, one gone since, or the taskbar, whose tray menu
        // opened the box: the first ordinary one that does not stay on top.
        for noted in [0, 99, 1, 3, 6] {
            assert_eq!(in_front(&all, noted), Some(&front), "{noted}");
        }
        // A dialog left open over the window the person was in, then over
        // one they were not in; and the dialog itself, where they were in it.
        let dialog = Listed {
            owners: vec![4],
            ..listed(7)
        };
        let beside = [dialog.clone(), front.clone(), listed(5)];
        assert_eq!(in_front(&beside, 4), Some(&front));
        assert_eq!(in_front(&beside, 5), Some(&dialog));
        assert_eq!(in_front(&beside, 7), Some(&dialog));
        // The dialog's own dialog.
        let further = Listed {
            owners: vec![7, 4],
            ..listed(8)
        };
        let beside = [further.clone(), dialog.clone(), front.clone()];
        assert_eq!(in_front(&beside, 4), Some(&front));
        assert_eq!(in_front(&beside, 7), Some(&dialog));
        assert_eq!(in_front(&beside, 8), Some(&further));
        // Two windows of an app that keeps a hidden one as the owner of all
        // its windows: the first, as with any two.
        let sibling = |id| Listed {
            owners: vec![9],
            ..listed(id)
        };
        assert_eq!(in_front(&[sibling(4), sibling(5)], 5), Some(&sibling(4)));
        // Nothing but the desktop and what floats over it: the display.
        assert_eq!(in_front(&[taskbar, pinned, sliver, desktop], 0), None);
        assert_eq!(in_front(&[], 4), None);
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
