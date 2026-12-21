//! Where the quick message box shows: on the monitor with the pointer, in
//! the coordinates each platform lays its monitors out in.

use tauri::{AppHandle, LogicalPosition, Monitor, PhysicalPosition, Position, Runtime};

use super::{TOP_SHARE, WIDTH};

/// The box's spot on the monitor with the pointer, as this platform's
/// windows take a position.
pub(super) fn spot<R: Runtime>(app: &AppHandle<R>) -> Option<Position> {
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
    place(&displays, primary, pointer, DESKTOP_IN_PIXELS)
        .map(|spot| position(spot, DESKTOP_IN_PIXELS))
}

/// A monitor as Tauri gives it: in physical pixels, and its scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Display {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
}

impl Display {
    fn of(monitor: &Monitor) -> Self {
        Self {
            x: f64::from(monitor.position().x),
            y: f64::from(monitor.position().y),
            width: f64::from(monitor.size().width),
            height: f64::from(monitor.size().height),
            scale: monitor.scale_factor(),
        }
    }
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
                per_point: scale,
            }
        } else {
            Self {
                x: display.x / scale,
                y: display.y / scale,
                width: display.width / scale,
                height: display.height / scale,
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

/// Where the box's top-left corner goes, in the desktop's coordinates: on the
/// monitor with the pointer, or else on the primary one, centred, its top
/// [`TOP_SHARE`] of the monitor's height down. Tauri gives the pointer in
/// pixels at the primary monitor's scale on macOS and Linux. `None` without
/// monitors.
fn place(
    displays: &[Display],
    primary: Option<usize>,
    pointer: Option<(f64, f64)>,
    in_pixels: bool,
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
    let width = WIDTH * area.per_point;
    Some((
        area.x + ((area.width - width) / 2.0).max(0.0),
        area.y + area.height * TOP_SHARE,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f64, y: f64, width: f64, height: f64, scale: f64) -> Display {
        Display {
            x,
            y,
            width,
            height,
            scale,
        }
    }

    #[test]
    fn the_box_sits_centred_on_the_monitor_with_the_pointer() {
        let one = [display(0.0, 0.0, 1920.0, 1080.0, 1.0)];
        for in_pixels in [false, true] {
            assert_eq!(
                place(&one, Some(0), Some((100.0, 100.0)), in_pixels),
                Some((640.0, 1080.0 * 0.22))
            );
        }
        assert_eq!(place(&[], None, Some((1.0, 1.0)), false), None);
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
            place(&displays, Some(0), Some((3000.0, 200.0)), false),
            Some((1440.0 + 640.0, 1080.0 * 0.22))
        );
        // At (100, 100) points, on the primary one.
        assert_eq!(
            place(&displays, Some(0), Some((200.0, 200.0)), false),
            Some((400.0, 900.0 * 0.22))
        );

        // A primary monitor at scale 1, and one at scale 2 (2560 x 1440 points)
        // to its right: the pointer at (2000, 500) points is on the second.
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(3840.0, 0.0, 5120.0, 2880.0, 2.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((2000.0, 500.0)), false),
            Some((1920.0 + 960.0, 1440.0 * 0.22))
        );
    }

    /// Windows: monitors and the pointer in pixels; the box is 640 points
    /// wide, which is 1280 pixels on a monitor at scale 2.
    #[test]
    fn on_a_desktop_in_pixels_the_box_spans_its_monitors_pixels() {
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(1920.0, 0.0, 3840.0, 2160.0, 2.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((2500.0, 300.0)), true),
            Some((1920.0 + 1280.0, 2160.0 * 0.22))
        );
        assert_eq!(
            place(&displays, Some(0), Some((10.0, 10.0)), true),
            Some((640.0, 1080.0 * 0.22))
        );
        // A monitor to the left of the primary one.
        let displays = [
            display(0.0, 0.0, 1920.0, 1080.0, 1.0),
            display(-1920.0, -200.0, 1920.0, 1080.0, 1.0),
        ];
        assert_eq!(
            place(&displays, Some(0), Some((-5.0, 0.0)), true),
            Some((-1920.0 + 640.0, -200.0 + 1080.0 * 0.22))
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
                place(&displays, Some(1), pointer, false),
                Some((400.0, 900.0 * 0.22)),
                "{pointer:?}"
            );
        }
        // Without a known primary monitor, the first one Tauri lists.
        assert_eq!(
            place(&displays, None, None, false),
            Some((1920.0 + 640.0, 1080.0 * 0.22))
        );
        assert_eq!(
            place(&displays, Some(9), None, false),
            Some((1920.0 + 640.0, 1080.0 * 0.22))
        );
    }

    #[test]
    fn a_monitor_narrower_than_the_box_has_it_at_its_left_edge() {
        let narrow = [display(100.0, 0.0, 600.0, 800.0, 1.0)];
        assert_eq!(
            place(&narrow, Some(0), None, true),
            Some((100.0, 800.0 * 0.22))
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
}
