//! A picture of what the person was looking at, for the message they are
//! writing in the quick message box (#3098). One press in the box takes the
//! window in front under it, or the box's display when no window is in front,
//! with the box left out. It is taken only when the box asks, handed to the
//! box's page as a PNG and kept nowhere: on macOS, the file the system's tool
//! writes is gone before this answers. macOS alone has a permission for this.
//! It is asked for only by [`quick_message_capture_ask`], which only the box
//! may call: until it has been, no picture is tried, since a first try would
//! make the system ask.
//!
//! On Linux only under X11: under Wayland the box shows no button.

use serde::Serialize;
use tauri::{Runtime, WebviewWindow};

use super::is_box;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(windows, target_os = "linux", test))]
mod screen;

#[cfg(all(target_os = "macos", not(test)))]
pub(super) use macos::window_owner;
#[cfg(all(any(windows, target_os = "linux"), not(test)))]
pub(super) use screen::note_front;

/// What a press would take now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum CaptureTarget {
    /// The window in front, said by its app's name: empty where the system
    /// gives none.
    Window { app: String },
    /// The display the box is on: no window is in front.
    Screen,
}

impl CaptureTarget {
    /// The window in front. `app`: its app's name as the system has it, which
    /// that app chose.
    fn window(app: &str) -> Self {
        Self::Window {
            app: name_of_one_line(app),
        }
    }
}

/// In characters: an app's name fits, and the button's name stays one.
const LONGEST_NAME: usize = 48;

/// Another program's name for itself, as the box may say it: one line, no
/// longer than a name, and without the characters nobody sees, of which some
/// turn round the words beside them.
fn name_of_one_line(name: &str) -> String {
    let unseen = |character: &char| {
        matches!(
            character,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
    };
    let seen: String = name.chars().filter(|it| !unseen(it)).collect();
    let words = seen.split(|it: char| it.is_whitespace() || it.is_control());
    let line = words
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match line.char_indices().nth(LONGEST_NAME) {
        None => line,
        Some(_) => {
            let first: String = line.chars().take(LONGEST_NAME - 1).collect();
            format!("{}…", first.trim_end())
        }
    }
}

/// The picture as a base64 PNG, its size in physical px, and what it is of.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuickPicture {
    png_b64: String,
    width: i64,
    height: i64,
    of: CaptureTarget,
}

/// The system has not allowed this app to see other apps' windows. The
/// feedback dialog's capture says the same of its own, in the same words.
#[cfg(any(target_os = "macos", test))]
const NOT_ALLOWED: &str = "screen_recording_permission";
/// Nor has it asked the person since the app started: the box says that it
/// will, and the person goes on from there.
#[cfg(any(target_os = "macos", test))]
const NOT_ASKED: &str = "screen_recording_not_asked";
/// Allowed, and still no picture: the window went away meanwhile, or the
/// system's tool failed.
const NOT_TAKEN: &str = "screencapture_failed";
/// This system has no permission to ask for.
#[cfg(not(target_os = "macos"))]
const NOT_HERE: &str = "unsupported_platform";
const BOX_ONLY: &str = "quick_message_window_required";

/// A window on screen, as the system lists them from the front to the back.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    id: u32,
    pid: i64,
    /// 0 for an app's ordinary windows; panels, menus and the system's own
    /// sit on other layers.
    layer: i64,
    alpha: f64,
    /// Its frame in points, from the top left of the main display.
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    app: String,
}

/// Where a display is, as [`Listed`] says it of a window.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
struct Display {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// In points: a window smaller than this on either side is a sliver some app
/// keeps on screen, not what a person was looking at.
#[cfg(any(target_os = "macos", test))]
const SLIVER: f64 = 64.0;

/// An app's ordinary window that can be seen and is more than a sliver.
#[cfg(any(target_os = "macos", test))]
fn ordinary(window: &Listed) -> bool {
    window.layer == 0 && window.alpha > 0.0 && window.width >= SLIVER && window.height >= SLIVER
}

/// Whether more than a sliver of the window lies on one of the `displays`.
/// While the person has the desktop shown, macOS keeps every window past an
/// edge and lists it as it always does: on a single display, macOS 26 left 12
/// points of it in sight below the menu bar or at the side, and 27 at the
/// bottom or at the side. With no display known, nothing is ruled out.
#[cfg(any(target_os = "macos", test))]
fn in_sight(window: &Listed, displays: &[Display]) -> bool {
    let shows = |display: &Display| {
        let right = (window.x + window.width).min(display.x + display.width);
        let bottom = (window.y + window.height).min(display.y + display.height);
        right - window.x.max(display.x) >= SLIVER && bottom - window.y.max(display.y) >= SLIVER
    };
    displays.is_empty() || displays.iter().any(shows)
}

/// In points: a window taller than this is no bar. An app in full screen
/// keeps its title bar as a window of its own in front of the one it belongs
/// to, 72 points high on macOS 15 and 68 on 26 and 27 where it holds a title
/// alone; an app's toolbar, tabs and other bars come on top of that.
#[cfg(any(target_os = "macos", test))]
const BAR: f64 = 200.0;

/// Whether `bar` is the bar of `window`: the same app's, as wide, no taller
/// than a bar, and laid along its top.
#[cfg(any(target_os = "macos", test))]
fn bar_of(bar: &Listed, window: &Listed) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 1.0;
    bar.pid == window.pid
        && near(bar.x, window.x)
        && near(bar.width, window.width)
        && bar.height <= BAR
        && bar.height < window.height
        && bar.y < window.y + 1.0
}

/// The window a person would call the one in front: the first ordinary one,
/// or the window behind it whose bar that is. Another of the app's windows,
/// such as a sheet, may lie between the two.
#[cfg(any(target_os = "macos", test))]
fn in_front<'a>(listed: &'a [Listed], displays: &[Display]) -> Option<&'a Listed> {
    let ordinary = |window: &Listed| ordinary(window) && in_sight(window, displays);
    let at = listed.iter().position(ordinary)?;
    let first = &listed[at];
    listed[at + 1..]
        .iter()
        .find(|window| ordinary(window) && bar_of(first, window))
        .or(Some(first))
}

/// Takes with the box out of the way, and brings it back whatever happened, a
/// panic included: a box left out of the way is one the person no longer
/// sees, or, on Windows, one their other captures of the screen do not show.
/// What the taking said comes first, then what bringing it back did.
fn out_of_the_way<T>(
    away: impl FnOnce() -> Result<(), String>,
    take: impl FnOnce() -> Result<T, String>,
    back: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    struct Back<F: FnOnce() -> Result<(), String>>(Option<F>);
    impl<F: FnOnce() -> Result<(), String>> Back<F> {
        fn now(&mut self) -> Result<(), String> {
            self.0.take().map_or(Ok(()), |back| back())
        }
    }
    impl<F: FnOnce() -> Result<(), String>> Drop for Back<F> {
        fn drop(&mut self) {
            // Nobody is left to hear how it went.
            let _ = self.now();
        }
    }
    let mut back = Back(Some(back));
    let taken = away().and_then(|()| take());
    let back = back.now();
    let taken = taken?;
    back?;
    Ok(taken)
}

/// Whether a picture may be tried now, or why not. `said`: what the system
/// says of its permission, which is its answer from the first time this run
/// of the app asked it: a person who allows the app later is still told no
/// until the app starts again. `asked`: the system has asked the person
/// since the app started. Until it has, a try would make it ask, which only
/// the person's own press may. Once it has, the tool taking a window is the
/// answer: it takes none without the permission, on every macOS, and takes
/// it at once after the person allows it. A display is another matter:
/// macOS 15 and earlier write a picture of it with every window left out,
/// so a display is taken only where the system said yes.
#[cfg(any(target_os = "macos", test))]
fn may_try(said: bool, asked: bool, window: bool) -> Result<(), &'static str> {
    match (said, asked, window) {
        (true, _, _) | (false, true, true) => Ok(()),
        (false, false, _) => Err(NOT_ASKED),
        (false, true, false) => Err(NOT_ALLOWED),
    }
}

/// Why the tool took no picture of a window: where the system said the app
/// is allowed, the window went away or the tool failed; else the app is
/// still not allowed.
#[cfg(any(target_os = "macos", test))]
fn not_taken(said: bool) -> &'static str {
    if said {
        NOT_TAKEN
    } else {
        NOT_ALLOWED
    }
}

/// A 2x display's picture longer than this on its long edge (physical px)
/// is halved: at 1x it is still sharp, and small enough to travel to the
/// main window and to an agent.
const HALVED_ABOVE_PX: i64 = 2560;

/// The long edge to shrink a picture of this size to, or none to keep it.
/// `points`: the long edge of what it shows, in points. A picture with
/// fewer than about two pixels a point is kept whatever its size: from a 1x
/// display, or one at the 150% Windows gives many, halved text could not be
/// read.
fn fit(width: i64, height: i64, points: f64) -> Option<i64> {
    let long = width.max(height);
    let dense = long as f64 >= points * 1.9;
    (dense && long > HALVED_ABOVE_PX).then_some(long / 2)
}

/// What a press of the box's picture button would take now, for the button
/// to say: `None` where this system takes no picture, and the box then shows
/// no button. It asks the system for nothing. Only the box itself may ask. On
/// the main thread, where macOS reads the box's window; on Linux not: the X
/// server that lists the windows may be far away.
#[cfg_attr(not(target_os = "linux"), tauri::command)]
#[cfg_attr(target_os = "linux", tauri::command(async))]
pub(crate) fn quick_message_capture_target<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<Option<CaptureTarget>, String> {
    if !is_box(window.as_ref()) {
        return Err(BOX_ONLY.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        macos::target(&window).map(Some)
    }
    #[cfg(not(target_os = "macos"))]
    {
        screen::target(&window)
    }
}

/// Takes the picture. `screen_recording_not_asked` until the system has
/// asked the person, and `screen_recording_permission` where it has not
/// allowed it: this has the system ask nothing, and nothing is taken. Only
/// the box itself may ask.
#[tauri::command]
pub(crate) async fn quick_message_capture<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<QuickPicture, String> {
    if !is_box(window.as_ref()) {
        return Err(BOX_ONLY.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        macos::take(&window)
    }
    #[cfg(not(target_os = "macos"))]
    {
        screen::take(&window)
    }
}

/// Has the system ask the person for its permission, which it does once: a
/// person who said no is not asked again, and turns it on in the system's
/// settings. Whether the system said, before asking, that the app may take
/// pictures; where it did not, the next press of the button finds out. Only
/// the box itself may ask, so the system asks when the person presses the
/// box's button and at no other time. macOS alone has one to ask for.
#[tauri::command]
pub(crate) fn quick_message_capture_ask<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<bool, String> {
    if !is_box(window.as_ref()) {
        return Err(BOX_ONLY.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        // The system's question is an ordinary window, and opens where the
        // box is: under a box that floats over every window nobody could read
        // or answer it. The box floats again once the question gives the
        // front back, or when it next shows.
        if let Err(error) = window.set_always_on_top(false) {
            eprintln!("[quick-message] the box may cover the system's question: {error}");
        }
        Ok(macos::ask())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(NOT_HERE.to_owned())
    }
}

/// Opens the system's settings where the person allows the box's picture.
/// Only the box itself may ask: the app's general command for the system's
/// settings answers full windows only, and this opens the one place.
#[tauri::command]
pub(crate) fn quick_message_capture_settings<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<(), String> {
    if !is_box(window.as_ref()) {
        return Err(BOX_ONLY.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        macos::settings()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(NOT_HERE.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn listed(id: u32, layer: i64, width: f64, height: f64) -> Listed {
        Listed {
            id,
            pid: 7,
            layer,
            alpha: 1.0,
            x: 40.0,
            y: 60.0,
            width,
            height,
            app: format!("App {id}"),
        }
    }

    const MAIN: Display = Display {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };

    #[test]
    fn the_window_in_front_is_the_first_ordinary_one_that_can_be_seen() {
        let panel = listed(1, 3, 600.0, 400.0);
        let sliver = listed(2, 0, 1440.0, 24.0);
        let unseen = Listed {
            alpha: 0.0,
            ..listed(3, 0, 800.0, 600.0)
        };
        let front = listed(4, 0, 800.0, 600.0);
        let behind = listed(5, 0, 1200.0, 900.0);

        assert_eq!(
            in_front(
                &[
                    panel.clone(),
                    sliver.clone(),
                    unseen.clone(),
                    front.clone(),
                    behind
                ],
                &[MAIN]
            ),
            Some(&front)
        );
        // Nothing but the desktop: the picture is of the display.
        assert_eq!(in_front(&[panel, sliver, unseen], &[MAIN]), None);
        assert_eq!(in_front(&[], &[MAIN]), None);
    }

    #[test]
    fn a_window_that_the_shown_desktop_keeps_past_an_edge_is_not_in_front() {
        let at = |id, x, y| Listed {
            x,
            y,
            ..listed(id, 0, 1800.0, 957.0)
        };
        // As macOS 26 and 27 list a window at 60, 44 while the desktop shows:
        // past the top, and past the bottom.
        let (up, down) = (at(1, 60.0, -915.0), at(2, 60.0, 1068.0));
        assert_eq!(in_front(&[up.clone(), down.clone()], &[MAIN]), None);
        // And a smaller one: past the left edge.
        let left = Listed {
            x: -615.0,
            y: 42.0,
            ..listed(5, 0, 627.0, 677.0)
        };
        assert_eq!(in_front(std::slice::from_ref(&left), &[MAIN]), None);
        // One the person opened since is, and so is one that they have moved
        // half off the display themselves.
        let new = at(3, 60.0, 44.0);
        assert_eq!(in_front(&[new.clone(), up.clone()], &[MAIN]), Some(&new));
        let half = at(4, 60.0, 600.0);
        assert_eq!(in_front(&[half.clone(), up.clone()], &[MAIN]), Some(&half));
        // A display above the main one holds it. With none known, nothing is
        // ruled out.
        let above = Display { y: -1080.0, ..MAIN };
        let both = [MAIN, above];
        assert_eq!(in_front(&[down, up.clone()], &both), Some(&up));
        assert_eq!(in_front(std::slice::from_ref(&up), &[]), Some(&up));
    }

    #[test]
    fn an_app_in_full_screen_gives_its_window_and_not_the_bar_in_front_of_it() {
        let at_the_corner = |id, width, height| Listed {
            x: 0.0,
            y: 0.0,
            ..listed(id, 0, width, height)
        };
        // As macOS lists an app in full screen: its bar first.
        let bar = at_the_corner(1, 1280.0, 72.0);
        let document = at_the_corner(2, 1280.0, 960.0);
        assert_eq!(
            in_front(&[bar.clone(), document.clone()], &[MAIN]),
            Some(&document)
        );

        // Another app's window of that shape behind is no reason.
        let anothers = Listed {
            pid: 8,
            ..document.clone()
        };
        assert_eq!(in_front(&[bar.clone(), anothers], &[MAIN]), Some(&bar));
        // Nor is the same app's window somewhere else, or one as short.
        let elsewhere = Listed {
            x: 200.0,
            ..document.clone()
        };
        assert_eq!(in_front(&[bar.clone(), elsewhere], &[MAIN]), Some(&bar));
        let narrower = at_the_corner(3, 900.0, 960.0);
        assert_eq!(in_front(&[bar.clone(), narrower], &[MAIN]), Some(&bar));
        // A window in front of a bigger one of its app is itself in front,
        let small = listed(4, 0, 400.0, 300.0);
        let big = listed(5, 0, 1200.0, 900.0);
        assert_eq!(in_front(&[small.clone(), big], &[MAIN]), Some(&small));
        // also one as wide along the same top that is taller than any bar.
        let half = at_the_corner(6, 1440.0, 450.0);
        let whole = at_the_corner(7, 1440.0, 875.0);
        assert_eq!(
            in_front(&[half.clone(), whole.clone()], &[MAIN]),
            Some(&half)
        );
        // A bar with a toolbar and tabs in it is still its window's bar,
        let tall_bar = at_the_corner(8, 1280.0, 130.0);
        assert_eq!(
            in_front(&[tall_bar, document.clone()], &[MAIN]),
            Some(&document)
        );
        // and so is one with a sheet of the app between it and its window.
        let sheet = listed(9, 0, 500.0, 400.0);
        assert_eq!(
            in_front(&[bar.clone(), sheet, document.clone()], &[MAIN]),
            Some(&document)
        );
    }

    #[test]
    fn the_box_comes_back_whatever_became_of_the_picture() {
        use std::cell::RefCell;
        let done = RefCell::new(Vec::new());
        let step = |name: &'static str, result: Result<(), String>| {
            done.borrow_mut().push(name);
            result
        };
        let ran = || std::mem::take(&mut *done.borrow_mut());
        let no = |why: &str| Err(why.to_owned());

        let taken = out_of_the_way(
            || step("away", Ok(())),
            || step("take", Ok(())).map(|()| 7),
            || step("back", Ok(())),
        );
        assert_eq!(taken, Ok(7));
        assert_eq!(ran(), ["away", "take", "back"]);
        // It did not go out of the way in time: nothing is taken, and it is
        // still asked back, for that change may yet come.
        let taken = out_of_the_way(
            || step("away", no("slow")),
            || step("take", Ok(())),
            || step("back", Ok(())),
        );
        assert_eq!(taken, no("slow"));
        assert_eq!(ran(), ["away", "back"]);
        // No picture: back all the same, and the taking's word is the one said,
        let taken = out_of_the_way(
            || step("away", Ok(())),
            || step("take", no("none")),
            || step("back", no("stuck")),
        );
        assert_eq!(taken, no("none"));
        assert_eq!(ran(), ["away", "take", "back"]);
        // and a box that did not come back is said even over a good picture.
        let taken = out_of_the_way(
            || step("away", Ok(())),
            || step("take", Ok(())),
            || step("back", no("stuck")),
        );
        assert_eq!(taken, no("stuck"));
        assert_eq!(ran(), ["away", "take", "back"]);
        // A panic, at either step, passes by only once the box is back.
        let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            out_of_the_way(
                || step("away", Ok(())),
                || -> Result<(), String> { panic!("the picture's own fault") },
                || step("back", Ok(())),
            )
        }));
        assert!(taken.is_err());
        assert_eq!(ran(), ["away", "back"]);
        let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            out_of_the_way(
                || panic!("the window's own fault"),
                || step("take", Ok(())),
                || step("back", Ok(())),
            )
        }));
        assert!(taken.is_err());
        assert_eq!(ran(), ["back"]);
    }

    #[test]
    fn an_apps_name_is_one_short_line_that_turns_nothing_round() {
        let said = |name: &str| match CaptureTarget::window(name) {
            CaptureTarget::Window { app } => app,
            CaptureTarget::Screen => unreachable!(),
        };
        for name in [
            "Timetable",
            "Visual Tables 2",
            "시간표",
            "Zeitplan für Büros",
            "",
        ] {
            assert_eq!(said(name), name);
        }
        assert_eq!(
            said("  Time\ttable\r\n\u{0}of \u{2028} today "),
            "Time table of today"
        );
        assert_eq!(
            said("\u{202e}elbatemiT\u{202c}\u{2066}!\u{2069}"),
            "elbatemiT!"
        );
        assert_eq!(said("Time\u{200b}table\u{feff}\u{200f}"), "Timetable");
        assert_eq!(said("\u{1b}[31mTimetable\u{9b}0m"), "[31mTimetable 0m");
        assert_eq!(said("\u{202e}\n \u{200b}"), "");
        // Joined letters and signs stay whole.
        assert_eq!(
            said("👩\u{200d}💻 می\u{200c}خواهم"),
            "👩\u{200d}💻 می\u{200c}خواهم"
        );

        let long = "Tables ".repeat(4000);
        let short = said(&long);
        assert_eq!(short.chars().count(), LONGEST_NAME);
        assert!(short.starts_with("Tables Tables ") && short.ends_with('…'));
        let fits = "ㅁ".repeat(LONGEST_NAME);
        assert_eq!(said(&fits), fits);
        assert_eq!(said(&format!("{fits}ㅁ")).chars().count(), LONGEST_NAME);
    }

    #[test]
    fn nothing_is_tried_until_the_system_has_asked_the_person() {
        // The system said yes: a window and a display alike.
        for asked in [false, true] {
            assert_eq!(may_try(true, asked, true), Ok(()));
            assert_eq!(may_try(true, asked, false), Ok(()));
        }
        // It said no and has not asked the person: a try would make it ask.
        assert_eq!(may_try(false, false, true), Err(NOT_ASKED));
        assert_eq!(may_try(false, false, false), Err(NOT_ASKED));
        // It has asked: its no may be an old one, and the tool taking a
        // window says which. A display's picture would not.
        assert_eq!(may_try(false, true, true), Ok(()));
        assert_eq!(may_try(false, true, false), Err(NOT_ALLOWED));

        assert_eq!(not_taken(true), "screencapture_failed");
        assert_eq!(not_taken(false), NOT_ALLOWED);
    }

    #[test]
    fn a_2x_picture_past_the_bound_is_halved_and_others_are_kept() {
        // A 5K display at 2x comes down to its size in points.
        assert_eq!(fit(5120, 2880, 2560.0), Some(2560));
        // A window on a 2x laptop display.
        assert_eq!(fit(3024, 1964, 1512.0), Some(1512));
        // A tall one: the long edge is its height.
        assert_eq!(fit(1200, 3000, 1500.0), Some(1500));
        assert_eq!(fit(2560, 1440, 1280.0), None);
        assert_eq!(fit(1280, 800, 1280.0), None);
        // A wide display at 1x has no pixels to spare: kept, however long.
        assert_eq!(fit(3440, 1440, 3440.0), None);
        assert_eq!(fit(3840, 2160, 3840.0), None);
        // Nor has one at 150% or 175%.
        assert_eq!(fit(3840, 2160, 2560.0), None);
        assert_eq!(fit(3840, 2160, 3840.0 / 1.75), None);
    }

    #[test]
    fn the_page_reads_what_a_press_takes_and_the_picture_by_these_names() {
        assert_eq!(
            serde_json::to_value(CaptureTarget::Window {
                app: "Timetable".to_owned()
            })
            .unwrap(),
            json!({ "kind": "window", "app": "Timetable" })
        );
        assert_eq!(
            serde_json::to_value(CaptureTarget::Screen).unwrap(),
            json!({ "kind": "screen" })
        );
        assert_eq!(
            serde_json::to_value(QuickPicture {
                png_b64: "AAAA".to_owned(),
                width: 4,
                height: 2,
                of: CaptureTarget::Screen,
            })
            .unwrap(),
            json!({ "pngB64": "AAAA", "width": 4, "height": 2, "of": { "kind": "screen" } })
        );
        // The feedback dialog's capture says a missing permission in the
        // same words: one reading of it in the pages.
        assert_eq!(NOT_ALLOWED, "screen_recording_permission");
        assert_eq!(NOT_ASKED, "screen_recording_not_asked");
    }
}
