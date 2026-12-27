//! Where the quick message box shows: on the monitor with the pointer, in
//! the coordinates each platform lays its monitors out in.

use tauri::{AppHandle, LogicalPosition, Monitor, PhysicalPosition, Position, Runtime};

use super::{MAX_HEIGHT, MIN_HEIGHT, TOP_SHARE};

/// The room, in logical points, kept between the box and the edges of its
/// monitor's work area.
const EDGE: f64 = 12.0;

/// The spot of the box's window, `width` logical points wide, on the monitor
/// with the pointer, as this platform's windows take a position.
pub(super) fn spot<R: Runtime>(app: &AppHandle<R>, width: f64) -> Option<Position> {
    let displays: Vec<Display> = app
        .available_monitors()
        .ok()?
        .iter()
        .map(Display::of)
        .collect();
    let primary = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| Display::of(&monitor));
    let primary =
        primary.and_then(|primary| displays.iter().position(|display| *display == primary));
    let pointer = app
        .cursor_position()
        .ok()
        .map(|pointer| (pointer.x, pointer.y));
    place(&displays, primary, pointer, DESKTOP_IN_PIXELS, width)
        .map(|spot| position(spot, DESKTOP_IN_PIXELS))
}

/// A monitor as Tauri gives it: in physical pixels, and its scale factor.
/// `work_y` and `work_height` span its work area: the part the system's
/// menu bar, taskbar or Dock leaves free.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Display {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    work_y: f64,
    work_height: f64,
    scale: f64,
}

impl Display {
    fn of(monitor: &Monitor) -> Self {
        let work = monitor.work_area();
        Self {
            x: f64::from(monitor.position().x),
            y: f64::from(monitor.position().y),
            width: f64::from(monitor.size().width),
            height: f64::from(monitor.size().height),
            work_y: f64::from(work.position.y),
            work_height: f64::from(work.size.height),
            scale: monitor.scale_factor(),
        }
    }
}

/// `height`, in logical points, cut to what fits between the box's top and
/// the bottom of its monitor's work area, so the box never grows under the
/// taskbar or Dock or off the screen. `top` is the box's top edge as Tauri
/// gives a window's position.
pub(super) fn fitted_height(height: f64, top: f64, monitor: &Monitor) -> f64 {
    let display = Display::of(monitor);
    fitted(
        height,
        top,
        display.work_y + display.work_height,
        display.scale,
    )
}

fn fitted(height: f64, top: f64, work_bottom: f64, scale: f64) -> f64 {
    let room = (work_bottom - top) / sane(scale) - EDGE;
    height.min(room).max(MIN_HEIGHT)
}

/// Whether the desktop lays its monitors out in physical pixels, as Windows
/// does. macOS and Linux lay them out in logical points, and Tauri gives each
/// monitor's position in pixels at that monitor's own scale, so the monitors
/// line up only once each is divided by its scale again.
const DESKTOP_IN_PIXELS: bool = cfg!(windows);

/// A monitor in the desktop's coordinates, and how many of them one logical
/// point of it spans.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    work_y: f64,
    work_height: f64,
    per_point: f64,
}

impl Area {
    fn of(display: &Display, in_pixels: bool) -> Self {
        let scale = sane(display.scale);
        if in_pixels {
            Self {
                x: display.x,
                y: display.y,
                width: display.width,
                height: display.height,
                work_y: display.work_y,
                work_height: display.work_height,
                per_point: scale,
            }
        } else {
            Self {
                x: display.x / scale,
                y: display.y / scale,
                width: display.width / scale,
                height: display.height / scale,
                work_y: display.work_y / scale,
                work_height: display.work_height / scale,
                per_point: 1.0,
            }
        }
    }

    fn holds(&self, (x, y): (f64, f64)) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

fn sane(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Where the top-left corner of the box's window, `width` logical points
/// wide, goes, in the desktop's coordinates: on the
/// monitor with the pointer, or else on the primary one, centred, its top
/// [`TOP_SHARE`] of the monitor's height down. On a monitor too short for
/// that, the top goes up until the tallest box still ends above the work
/// area's bottom, and never above the work area's top. Tauri gives the
/// pointer in pixels at the primary monitor's scale on macOS and Linux.
/// `None` without monitors.
fn place(
    displays: &[Display],
    primary: Option<usize>,
    pointer: Option<(f64, f64)>,
    in_pixels: bool,
    width: f64,
) -> Option<(f64, f64)> {
    let primary = primary.filter(|index| *index < displays.len()).unwrap_or(0);
    let pointer_scale = sane(displays.get(primary)?.scale);
    let areas: Vec<Area> = displays
        .iter()
        .map(|display| Area::of(display, in_pixels))
        .collect();
    let pointer = pointer.map(|(x, y)| {
        if in_pixels {
            (x, y)
        } else {
            (x / pointer_scale, y / pointer_scale)
        }
    });
    let area = pointer
        .and_then(|pointer| areas.iter().find(|area| area.holds(pointer)))
        .unwrap_or(&areas[primary]);
    let width = width * area.per_point;
    let lowest = area.work_y + area.work_height - (MAX_HEIGHT + EDGE) * area.per_point;
    let highest = area.work_y + EDGE * area.per_point;
    Some((
        area.x + ((area.width - width) / 2.0).max(0.0),
        (area.y + area.height * TOP_SHARE).min(lowest).max(highest),
    ))
}

/// [`place`]'s spot as a window's position.
fn position((x, y): (f64, f64), in_pixels: bool) -> Position {
    if in_pixels {
        PhysicalPosition::new(x.round() as i32, y.round() as i32).into()
    } else {
        LogicalPosition::new(x, y).into()
    }
}

/// How many times [`settle`] moves a shown window whose position still
/// differs from the target on Windows: the first moves it back onto the
/// target monitor (triggering `WM_DPICHANGED` across scales), and a second
/// snaps the top-left corner if DPI scaling nudged it.
#[cfg(any(windows, test))]
const MAX_SETTLE_TRIES: usize = 2;

/// Moves a shown window to `expected` while `read` reports another physical
/// position, up to [`MAX_SETTLE_TRIES`] times.
#[cfg(any(windows, test))]
pub(super) fn settle<E>(
    expected: PhysicalPosition<i32>,
    mut read: impl FnMut() -> Result<PhysicalPosition<i32>, E>,
    mut place: impl FnMut(PhysicalPosition<i32>) -> Result<(), E>,
) -> Result<(), E> {
    for _ in 0..MAX_SETTLE_TRIES {
        if read()? == expected {
            return Ok(());
        }
        place(expected)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quick_message::{BOX_WIDTH, WIDTH};

    /// A monitor whose work area is all of it.
    fn display(x: f64, y: f64, width: f64, height: f64, scale: f64) -> Display {
        Display {
            x,
            y,
            width,
            height,
            work_y: y,
            work_height: height,
            scale,
        }
    }

    /// `display` with a menu bar `above` and a taskbar or Dock `below`, in
    /// its own pixels.
    fn with_bars(display: Display, above: f64, below: f64) -> Display {
        Display {
            work_y: display.y + above,
            work_height: display.height - above - below,
            ..display
        }
    }

    #[test]
    fn on_a_short_monitor_the_box_goes_up_until_its_tallest_fits_the_work_area() {
        // 1366 x 768 with a 40 px taskbar: 22% down is 169, and a 640 point
        // box from there would end at 809. The top goes up to 728 - 652.
        let short = [with_bars(display(0.0, 0.0, 1366.0, 768.0, 1.0), 0.0, 40.0)];
        for in_pixels in [false, true] {
            assert_eq!(
                place(&short, Some(0), None, in_pixels, WIDTH),
                Some((347.0, 76.0))
            );
        }
        // 1920 x 1080 at 150% on Windows, a 60 px taskbar: 652 points are 978
        // pixels, so the top is 1020 - 978.
        let scaled = [with_bars(display(0.0, 0.0, 1920.0, 1080.0, 1.5), 0.0, 60.0)];
        assert_eq!(
            place(&scaled, Some(0), None, true, WIDTH),
            Some((456.0, 42.0))
        );
        // A 1280 x 800 point Mac at scale 2 with a 25 point menu bar and a
        // 70 point Dock: the work area ends at 730, so the top is 78.
        let mac = [with_bars(
            display(0.0, 0.0, 2560.0, 1600.0, 2.0),
            50.0,
            140.0,
        )];
        assert_eq!(
            place(&mac, Some(0), None, false, WIDTH),
            Some((304.0, 78.0))
        );
    }

    #[test]
    fn the_box_never_starts_above_the_work_area() {
        // Too short for the tallest box at all: under the menu bar's edge.
        let tiny = [with_bars(display(0.0, 0.0, 1024.0, 600.0, 1.0), 30.0, 0.0)];
        assert_eq!(
            place(&tiny, Some(0), None, true, WIDTH),
            Some((176.0, 42.0))
        );
        // A tall monitor keeps the box 22% down, clear of its menu bar.
        let tall = [with_bars(display(0.0, 0.0, 1920.0, 1200.0, 1.0), 30.0, 0.0)];
        assert_eq!(
            place(&tall, Some(0), None, true, WIDTH),
            Some((624.0, 1200.0 * 0.22))
        );
    }

    #[test]
    fn a_height_is_cut_to_the_room_above_the_work_areas_bottom() {
        // The box's top at 300 px on a monitor whose work area ends at 728.
        assert_eq!(fitted(640.0, 300.0, 728.0, 1.0), 416.0);
        assert_eq!(fitted(200.0, 300.0, 728.0, 1.0), 200.0);
        // At scale 2 the same pixels are half the points.
        assert_eq!(fitted(640.0, 300.0, 728.0, 2.0), 202.0);
        // Never under the smallest box, wherever it was dragged, and a scale
        // that is no number reads as 1.
        assert_eq!(fitted(640.0, 700.0, 728.0, 1.0), MIN_HEIGHT);
        assert_eq!(fitted(640.0, 900.0, 728.0, 1.0), MIN_HEIGHT);
        assert_eq!(fitted(640.0, 300.0, 728.0, f64::NAN), 416.0);
    }

    #[test]
    fn the_box_sits_centred_on_the_monitor_with_the_pointer() {
        let one = [display(0.0, 0.0, 1920.0, 1080.0, 1.0)];
        for in_pixels in [false, true] {
            assert_eq!(
                place(&one, Some(0), Some((100.0, 100.0)), in_pixels, WIDTH),
                Some((624.0, 1080.0 * 0.22))
            );
            // The opaque box on Linux has no room around it: its card sits
            // where the see-through window's card does.
            assert_eq!(
                place(&one, Some(0), Some((100.0, 100.0)), in_pixels, BOX_WIDTH),
                Some((652.0, 1080.0 * 0.22))
            );
        }
        assert_eq!(place(&[], None, Some((1.0, 1.0)), false, WIDTH), None);
    }

    /// macOS and Linux: each monitor's pixels at its own scale, the pointer's
    /// at the primary monitor's.
    #[test]
    fn on_a_desktop_in_points_each_monitor_is_read_at_its_own_scale() {
        // A primary monitor at scale 2 (1440 x 900 points), and one at scale
        // 1 to its right.
        let displays = [
            display(0.0, 0.0, 2880.0, 1800.0, 2.0),
            display(1440.0, 0.0, 1920.0, 1080.0, 1.0),
        ];
        // The pointer at (1500, 100) points, on the second monitor.
        assert_eq!(
            place(&displays, Some(0), Some((3000.0, 200.0)), false, WIDTH),
            Some((1440.0 + 624.0, 1080.0 * 0.22))
        );
        // At (100, 100) points, on the primary one.
        assert_eq!(
            place(&displays, Some(0), Some((200.0, 200.0)), false, WIDTH),
            Some((384.0, 900.0 * 0.22))
        );

        // A primary monitor at scale 1, and one at scale 2 (2560 x 1440 points)
        // to its right: the pointer at (2000, 500) points is on the second.
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(3840.0, 0.0, 5120.0, 2880.0, 2.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((2000.0, 500.0)), false, WIDTH),
            Some((1920.0 + 944.0, 1440.0 * 0.22))
        );
    }

    /// Windows: monitors and the pointer in pixels; the box's window is 672
    /// points wide, which is 1344 pixels on a monitor at scale 2.
    #[test]
    fn on_a_desktop_in_pixels_the_box_spans_its_monitors_pixels() {
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(1920.0, 0.0, 3840.0, 2160.0, 2.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((2500.0, 300.0)), true, WIDTH),
            Some((1920.0 + 1248.0, 2160.0 * 0.22))
        );
        assert_eq!(
            place(&displays, Some(0), Some((10.0, 10.0)), true, WIDTH),
            Some((624.0, 1080.0 * 0.22))
        );
        // A monitor to the left of the primary one.
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(-1920.0, -200.0, 1920.0, 1080.0, 1.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((-5.0, 0.0)), true, WIDTH),
            Some((-1920.0 + 624.0, -200.0 + 1080.0 * 0.22))
        );
    }

    #[test]
    fn a_pointer_on_no_monitor_leaves_the_box_on_the_primary_one() {
        let displays = [
            display(1920.0, 0.0, 1920.0, 1080.0, 1.0),
            display(0.0, 0.0, 2880.0, 1800.0, 2.0),
        ];
        for pointer in [Some((-50.0, -50.0)), Some((1e7, 0.0)), None] {
            assert_eq!(
                place(&displays, Some(1), pointer, false, WIDTH),
                Some((384.0, 900.0 * 0.22)),
                "{pointer:?}"
            );
        }
        // Without a known primary monitor, the first one Tauri lists.
        assert_eq!(
            place(&displays, None, None, false, WIDTH),
            Some((1920.0 + 624.0, 1080.0 * 0.22))
        );
        assert_eq!(
            place(&displays, Some(9), None, false, WIDTH),
            Some((1920.0 + 624.0, 1080.0 * 0.22))
        );
    }

    #[test]
    fn a_monitor_narrower_than_the_box_has_it_at_its_left_edge() {
        let narrow = [display(100.0, 0.0, 600.0, 1000.0, 1.0)];
        assert_eq!(
            place(&narrow, Some(0), None, true, WIDTH),
            Some((100.0, 1000.0 * 0.22))
        );
    }

    #[test]
    fn a_spot_is_a_logical_position_on_a_desktop_in_points_and_a_physical_one_in_pixels() {
        assert_eq!(
            position((10.4, 20.6), false),
            Position::Logical(LogicalPosition::new(10.4, 20.6))
        );
        assert_eq!(
            position((10.4, 20.6), true),
            Position::Physical(PhysicalPosition::new(10, 21))
        );
    }

    #[test]
    fn a_shown_box_already_at_its_spot_is_not_moved_again() {
        let expected = PhysicalPosition::new(-1784, 317);
        let mut reads = 0;
        let mut moves = Vec::new();
        assert_eq!(
            settle::<&str>(
                expected,
                || {
                    reads += 1;
                    Ok(expected)
                },
                |spot| {
                    moves.push(spot);
                    Ok(())
                },
            ),
            Ok(())
        );
        assert_eq!(reads, 1);
        assert!(moves.is_empty());
    }

    #[test]
    fn a_shown_box_left_on_another_monitor_is_moved_back_at_most_twice() {
        let expected = PhysicalPosition::new(-1784, 317);
        // First read sees the main-display spot Windows left it at; one move
        // puts it on the target monitor.
        let mut observed = [PhysicalPosition::new(583, 239), expected].into_iter();
        let mut moves = Vec::new();
        assert_eq!(
            settle::<&str>(
                expected,
                || Ok(observed.next().unwrap()),
                |spot| {
                    moves.push(spot);
                    Ok(())
                },
            ),
            Ok(())
        );
        assert_eq!(moves, vec![expected]);

        // If crossing scales nudges the top-left corner, a second move snaps
        // it back, and a position the system keeps clamping stops there.
        let mut observed = [
            PhysicalPosition::new(583, 239),
            PhysicalPosition::new(-1952, 276),
            PhysicalPosition::new(-1952, 276),
        ]
        .into_iter();
        let mut moves = Vec::new();
        assert_eq!(
            settle::<&str>(
                expected,
                || Ok(observed.next().unwrap()),
                |spot| {
                    moves.push(spot);
                    Ok(())
                },
            ),
            Ok(())
        );
        assert_eq!(moves, vec![expected, expected]);
    }

    #[test]
    fn settling_stops_on_an_error_from_reading_or_moving() {
        let expected = PhysicalPosition::new(-1784, 317);
        let mut moves = 0;
        assert_eq!(
            settle(
                expected,
                || Err("gone"),
                |_| {
                    moves += 1;
                    Ok(())
                },
            ),
            Err("gone")
        );
        assert_eq!(moves, 0);

        let mut reads = 0;
        assert_eq!(
            settle(
                expected,
                || {
                    reads += 1;
                    Ok(PhysicalPosition::new(583, 239))
                },
                |_| Err("refused"),
            ),
            Err("refused")
        );
        assert_eq!(reads, 1);
    }
}
