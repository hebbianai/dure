//! X11: what the window manager says of the windows, the pixels of the
//! screen, and how the box is out of them for an instant. Nothing here asks
//! another app: only the X server, for what it or the window manager holds.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gtk::gio;
use gtk::gio::prelude::AppInfoExt;
use x11rb::connection::Connection;
use x11rb::cookie::Cookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClipOrdering, ConnectionExt as _, CreateWindowAux, EventMask, GetGeometryReply,
    GetPropertyReply, GetWindowAttributesReply, ImageFormat, ImageOrder, MapState, PropMode,
    Rectangle, TranslateCoordinatesReply, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::{Area, Listed, Pixels, NOT_TAKEN};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _GTK_APPLICATION_ID,
        _GTK_FRAME_EXTENTS,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST_STACKING,
        _NET_CURRENT_DESKTOP,
        _NET_FRAME_EXTENTS,
        _NET_WM_DESKTOP,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_WINDOW_OPACITY,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_COMBO,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DIALOG,
        _NET_WM_WINDOW_TYPE_DND,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_TYPE_DROPDOWN_MENU,
        _NET_WM_WINDOW_TYPE_MENU,
        _NET_WM_WINDOW_TYPE_NORMAL,
        _NET_WM_WINDOW_TYPE_NOTIFICATION,
        _NET_WM_WINDOW_TYPE_POPUP_MENU,
        _NET_WM_WINDOW_TYPE_SPLASH,
        _NET_WM_WINDOW_TYPE_TOOLBAR,
        _NET_WM_WINDOW_TYPE_TOOLTIP,
        _NET_WM_WINDOW_TYPE_UTILITY,
    }
}

/// A connection of its own to the X server, for one question or picture.
struct Session {
    x: RustConnection,
    screen: usize,
    root: Window,
    atoms: Atoms,
}

fn failed(error: impl std::fmt::Display) -> String {
    format!("x11_failed: {error}")
}

/// The answer to come of a window's property.
type Held<'a> = Option<Cookie<'a, RustConnection, GetPropertyReply>>;

fn numbers(held: Held<'_>) -> Vec<u32> {
    held.and_then(|asked| asked.reply().ok())
        .and_then(|held| held.value32().map(Iterator::collect))
        .unwrap_or_default()
}

/// Several words end with a 0 each.
fn words(held: Held<'_>) -> Vec<String> {
    held.and_then(|asked| asked.reply().ok())
        .map(|held| {
            held.value
                .split(|byte| *byte == 0)
                .filter(|word| !word.is_empty())
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The questions about one window, asked and not yet answered.
struct Asked<'a> {
    id: Window,
    shown: Cookie<'a, RustConnection, GetWindowAttributesReply>,
    size: Cookie<'a, RustConnection, GetGeometryReply>,
    at: Cookie<'a, RustConnection, TranslateCoordinatesReply>,
    state: Held<'a>,
    desktop: Held<'a>,
    kinds: Held<'a>,
    owner: Held<'a>,
    drawn: Held<'a>,
    shadow: Held<'a>,
}

impl Session {
    /// None under Wayland, where a first connection could make the desktop
    /// start its X server for this alone.
    fn open() -> Result<Self, String> {
        if !takes_pictures() {
            return Err(NOT_TAKEN.to_owned());
        }
        let (x, screen) = x11rb::connect(None).map_err(failed)?;
        let atoms = Atoms::new(&x).map_err(failed)?.reply().map_err(failed)?;
        let root = x.setup().roots[screen].root;
        Ok(Self {
            x,
            screen,
            root,
            atoms,
        })
    }

    /// Asks what `window` holds under `name`: nothing, where it is gone too.
    fn ask(&self, window: Window, name: impl Into<Atom>) -> Held<'_> {
        self.x
            .get_property(false, window, name, AtomEnum::ANY, 0, 4096)
            .ok()
    }

    /// All the displays together.
    fn whole(&self) -> Area {
        let screen = &self.x.setup().roots[self.screen];
        Area {
            x: 0,
            y: 0,
            width: screen.width_in_pixels.into(),
            height: screen.height_in_pixels.into(),
        }
    }

    /// Whether a compositor draws the windows onto the screen.
    fn composited(&self) -> bool {
        let name = format!("_NET_WM_CM_S{}", self.screen);
        self.x
            .intern_atom(false, name.as_bytes())
            .ok()
            .and_then(|asked| asked.reply().ok())
            .and_then(|name| self.x.get_selection_owner(name.atom).ok())
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|held| held.owner != x11rb::NONE)
    }

    /// The windows on the screen from the front to the back, without `own`.
    /// None where no window manager lists them, which is not the same as a
    /// server that does not answer. Everything is asked before any answer is
    /// waited for: the server may be another computer.
    fn listed(&self, own: isize) -> Result<Vec<Listed>, String> {
        let list = self
            .x
            .get_property(
                false,
                self.root,
                self.atoms._NET_CLIENT_LIST_STACKING,
                AtomEnum::ANY,
                0,
                4096,
            )
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let list: Vec<Window> = list.value32().map(Iterator::collect).unwrap_or_default();
        let desktop = self.ask(self.root, self.atoms._NET_CURRENT_DESKTOP);
        let asked: Vec<Asked> = list
            .into_iter()
            .rev()
            .filter(|window| *window as isize != own)
            .map(|window| self.ask_all(window))
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        let desktop = numbers(desktop).first().copied();
        Ok(asked
            .into_iter()
            .filter_map(|asked| self.seen(asked, desktop))
            .collect())
    }

    fn ask_all(&self, id: Window) -> Result<Asked<'_>, ConnectionError> {
        Ok(Asked {
            id,
            shown: self.x.get_window_attributes(id)?,
            size: self.x.get_geometry(id)?,
            at: self.x.translate_coordinates(id, self.root, 0, 0)?,
            state: self.ask(id, self.atoms._NET_WM_STATE),
            desktop: self.ask(id, self.atoms._NET_WM_DESKTOP),
            kinds: self.ask(id, self.atoms._NET_WM_WINDOW_TYPE),
            owner: self.ask(id, AtomEnum::WM_TRANSIENT_FOR),
            drawn: self.ask(id, self.atoms._NET_FRAME_EXTENTS),
            shadow: self.ask(id, self.atoms._GTK_FRAME_EXTENTS),
        })
    }

    /// A window as far as it shows on the screen, or none where it does not.
    /// `desktop`: the workspace the person is on.
    fn seen(&self, asked: Asked<'_>, desktop: Option<u32>) -> Option<Listed> {
        /// On every workspace.
        const ALL: u32 = u32::MAX;
        let state = numbers(asked.state);
        let elsewhere = numbers(asked.desktop)
            .first()
            .zip(desktop)
            .is_some_and(|(on, desktop)| *on != ALL && *on != desktop);
        let shown = asked.shown.reply().ok()?.map_state == MapState::VIEWABLE;
        if !shown || elsewhere || state.contains(&self.atoms._NET_WM_STATE_HIDDEN) {
            return None;
        }
        // Some window managers keep every dialog off the taskbar.
        let dialog = numbers(asked.owner)
            .first()
            .is_some_and(|owner| *owner != x11rb::NONE);
        let off_the_taskbar = state.contains(&self.atoms._NET_WM_STATE_SKIP_TASKBAR) && !dialog;
        let (size, at) = (asked.size.reply().ok()?, asked.at.reply().ok()?);
        let inside = Area {
            x: at.dst_x.into(),
            y: at.dst_y.into(),
            width: size.width.into(),
            height: size.height.into(),
        };
        Some(Listed {
            id: asked.id as isize,
            helper: helper(&numbers(asked.kinds), &self.atoms),
            aside: off_the_taskbar || state.contains(&self.atoms._NET_WM_STATE_ABOVE),
            area: framed(inside, &numbers(asked.drawn), &numbers(asked.shadow))
                .clipped(self.whole())?,
        })
    }

    /// The box's window drawn whole again, where it was `shaped` to nothing.
    fn put_back(&self, window: Window, shaped: bool) -> Result<(), String> {
        let seen = self
            .x
            .delete_property(window, self.atoms._NET_WM_WINDOW_OPACITY)
            .map_err(failed)
            .and_then(|asked| asked.check().map_err(failed));
        if shaped {
            // Whole again first, and only then with no shape of its own:
            // Mutter does not draw a window again that loses such a shape.
            self.shape(
                window,
                &Rectangle {
                    x: 0,
                    y: 0,
                    width: i16::MAX as u16,
                    height: i16::MAX as u16,
                },
            )?;
            std::thread::sleep(LOOK * 4);
            self.x
                .shape_mask(SO::SET, SK::BOUNDING, window, 0, 0, x11rb::NONE)
                .map_err(failed)?
                .check()
                .map_err(failed)?;
        }
        seen
    }

    fn shape(&self, window: Window, whole: &Rectangle) -> Result<(), String> {
        self.x
            .shape_rectangles(
                SO::SET,
                SK::BOUNDING,
                ClipOrdering::UNSORTED,
                window,
                0,
                0,
                std::slice::from_ref(whole),
            )
            .map_err(failed)?
            .check()
            .map_err(failed)
    }

    /// What the screen shows in `area`, which lies on it.
    fn pixels(&self, area: Area) -> Result<Pixels, String> {
        let setup = self.x.setup();
        let image = self
            .x
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                area.x as i16,
                area.y as i16,
                area.width as u16,
                area.height as u16,
                u32::MAX,
            )
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let format = setup
            .pixmap_formats
            .iter()
            .find(|format| format.depth == image.depth);
        let colours = setup.roots[self.screen]
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.visual_id == image.visual);
        let (Some(format), Some(colours)) = (format, colours) else {
            return Err(NOT_TAKEN.to_owned());
        };
        Layout {
            bits: format.bits_per_pixel.into(),
            pad: format.scanline_pad.into(),
            low_first: setup.image_byte_order == ImageOrder::LSB_FIRST,
            masks: [colours.red_mask, colours.green_mask, colours.blue_mask],
        }
        .read(area.width as usize, area.height as usize, &image.data)
        .ok_or_else(|| NOT_TAKEN.to_owned())
    }
}

/// Whether a window is no app's own: a bar, a menu, a palette. `kinds`: what
/// it says it is, the best word first. Toolkits put words of their own before
/// the common ones: the first common one counts, and a window that says none
/// is an app's.
fn helper(kinds: &[Atom], atoms: &Atoms) -> bool {
    let apps = [
        atoms._NET_WM_WINDOW_TYPE_NORMAL,
        atoms._NET_WM_WINDOW_TYPE_DIALOG,
    ];
    let helpers = [
        atoms._NET_WM_WINDOW_TYPE_COMBO,
        atoms._NET_WM_WINDOW_TYPE_DESKTOP,
        atoms._NET_WM_WINDOW_TYPE_DND,
        atoms._NET_WM_WINDOW_TYPE_DOCK,
        atoms._NET_WM_WINDOW_TYPE_DROPDOWN_MENU,
        atoms._NET_WM_WINDOW_TYPE_MENU,
        atoms._NET_WM_WINDOW_TYPE_NOTIFICATION,
        atoms._NET_WM_WINDOW_TYPE_POPUP_MENU,
        atoms._NET_WM_WINDOW_TYPE_SPLASH,
        atoms._NET_WM_WINDOW_TYPE_TOOLBAR,
        atoms._NET_WM_WINDOW_TYPE_TOOLTIP,
        atoms._NET_WM_WINDOW_TYPE_UTILITY,
    ];
    kinds
        .iter()
        .find(|kind| apps.contains(kind) || helpers.contains(kind))
        .is_some_and(|kind| helpers.contains(kind))
}

/// A window's frame as the person sees it. `inside`: the app's own part.
/// `drawn`: what the window manager draws around that; `shadow`: how much of
/// the app's own part is the see-through room it leaves for its shadow. Both
/// are left, right, top and bottom, or nothing. Any program may say anything
/// of its own window: no side counts for more than X11 has places.
fn framed(inside: Area, drawn: &[u32], shadow: &[u32]) -> Area {
    let sides = |sides: &[u32]| match *sides {
        [left, right, top, bottom, ..] => {
            [left, right, top, bottom].map(|side| side.min(i16::MAX as u32) as i32)
        }
        _ => [0; 4],
    };
    let (drawn, shadow) = (sides(drawn), sides(shadow));
    let [left, right, top, bottom] = [0, 1, 2, 3].map(|side| drawn[side] - shadow[side]);
    Area {
        x: inside.x - left,
        y: inside.y - top,
        width: inside.width + left + right,
        height: inside.height + top + bottom,
    }
}

/// How the X server hands over pixels.
struct Layout {
    bits: usize,
    /// Each row's length is a whole number of these, in bits.
    pad: usize,
    low_first: bool,
    /// Where red, green and blue lie in a pixel.
    masks: [u32; 3],
}

impl Layout {
    /// None where a pixel is no whole number of bytes, as on displays of 256
    /// colours or fewer, or where the bytes end early.
    fn read(&self, width: usize, height: usize, data: &[u8]) -> Option<Pixels> {
        let bytes = self.bits / 8;
        let whole = matches!(bytes, 2..=4) && self.bits.is_multiple_of(8);
        if !whole || self.pad == 0 || self.masks.contains(&0) {
            return None;
        }
        let row = (width * self.bits).div_ceil(self.pad) * self.pad / 8;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let line = data.get(y * row..y * row + width * bytes)?;
            for pixel in line.chunks_exact(bytes) {
                let join = |value: u32, byte: &u8| (value << 8) | u32::from(*byte);
                let value = if self.low_first {
                    pixel.iter().rev().fold(0, join)
                } else {
                    pixel.iter().fold(0, join)
                };
                rgb.extend(self.masks.map(|mask| {
                    let most = u64::from(mask >> mask.trailing_zeros());
                    let part = u64::from((value & mask) >> mask.trailing_zeros());
                    ((part * 255 + most / 2) / most) as u8
                }));
            }
        }
        Some(Pixels { width, height, rgb })
    }
}

/// Whether a picture can be taken here: not under Wayland, where the X
/// server knows only the few windows of old apps, and shows none of the rest.
pub(super) fn takes_pictures() -> bool {
    !crate::quick_message::shortcut::this_session_holds_none()
}

/// The window that has the front, or 0, and the windows a person sees.
#[cfg(not(test))]
pub(super) fn front(own: isize) -> Result<(isize, Vec<Listed>), String> {
    let session = Session::open()?;
    let front = session.ask(session.root, session.atoms._NET_ACTIVE_WINDOW);
    let front = numbers(front).first().map_or(0, |id| *id as isize);
    Ok((front, session.listed(own)?))
}

/// The windows a person sees, from the front to the back, without `own`.
pub(super) fn listed(own: isize) -> Result<Vec<Listed>, String> {
    Session::open()?.listed(own)
}

/// The name of the app window `id` is of, or empty where none is known.
pub(super) fn app(id: isize) -> String {
    let Ok(session) = Session::open() else {
        return String::new();
    };
    let window = id as Window;
    let pid = session.ask(window, session.atoms._NET_WM_PID);
    let said = session.ask(window, AtomEnum::WM_CLASS);
    let named = session.ask(window, session.atoms._GTK_APPLICATION_ID);
    if numbers(pid).first() == Some(&std::process::id()) {
        return gtk::glib::application_name().map_or_else(String::new, Into::into);
    }
    // What the app calls its windows: the second word names the app, the
    // first one of its parts.
    let (said, mut names) = (words(said), words(named));
    names.extend(said.iter().rev().cloned());
    names
        .iter()
        .flat_map(|name| [name.clone(), name.to_lowercase()])
        .find_map(|name| gio::DesktopAppInfo::new(&format!("{name}.desktop")))
        .map(|app| app.name().into())
        .or_else(|| said.last().cloned())
        .unwrap_or_default()
}

/// In logical points: a strip of the box, from its window's top, that holds
/// a part of the box in either form of the window, above the field with its
/// blinking caret, and lies clear of the box's round corners at the sides.
const STRIP: (i32, i32) = (20, 36);
const STRIP_IN: i32 = 52;
/// About a frame.
const LOOK: Duration = Duration::from_millis(16);
/// So many looks in a row that show the same: nothing is changing any more.
const STILL: usize = 4;
/// The same of the box's page, which the press itself may change: a line above
/// the field goes. The page draws that a few frames after the press came here.
const PAGE_STILL: usize = 7;
/// Looks at a page that never stands still.
const PAGE_LOOKS: usize = 20;
/// Without a compositor, what was under the box is drawn again by its own
/// app: what the screen shows sooner than this may be an empty place.
const DRAWN_AGAIN: Duration = Duration::from_millis(200);
/// A box still there after this long goes another way as well.
const OTHER_WAY: Duration = Duration::from_millis(250);
/// Something that moves under the box never stands still: enough waited.
const ENOUGH: Duration = Duration::from_millis(500);

/// What the looks at the box's place say, once it was told to go.
#[derive(Debug, PartialEq)]
enum Next {
    Look,
    OtherWay,
    /// It is out of what the screen shows, or it is not and will not be.
    Over(Result<(), ()>),
}

/// `gone`: the box's strip shows something else than the box. `same`: so many
/// looks in a row showed the same. `waited`: since it was told to go, of which
/// `least` is the time an empty place may last. `other_way`: it goes that way
/// already.
fn next(gone: bool, same: usize, waited: Duration, least: Duration, other_way: bool) -> Next {
    if gone && same >= STILL && waited >= least {
        Next::Over(Ok(()))
    } else if waited >= ENOUGH {
        Next::Over(if gone { Ok(()) } else { Err(()) })
    } else if waited >= OTHER_WAY && !gone && !other_way {
        Next::OtherWay
    } else {
        Next::Look
    }
}

/// The box's window, which a picture leaves out. X11 leaves no window out of
/// a picture alone, so the person sees the box go for that instant. It stays
/// where it is all the while and keeps the keyboard, which a window that
/// hides does not.
///
/// The box is shaped to nothing, which no compositor fades. Where one draws it
/// all the same, it turns see-through too, which some fade.
pub(super) struct Own {
    session: Session,
    window: Window,
    /// Takes the pointer while the box is shaped to nothing.
    cover: Cell<Option<Window>>,
}

impl Own {
    pub(super) fn new(id: isize) -> Result<Self, String> {
        Ok(Self {
            session: Session::open()?,
            window: id as Window,
            cover: Cell::new(None),
        })
    }

    /// Out of what the screen shows, once this answers.
    pub(super) fn away(&self) -> Result<(), String> {
        let area = self.area()?;
        let (Some(shown), Some(strip)) = (
            area.clipped(self.session.whole()),
            strip(area).clipped(self.session.whole()),
        ) else {
            return Err(NOT_TAKEN.to_owned());
        };
        // What the press changed in the box's page is drawn first, so that
        // what changes next is the box going.
        let mut before = self.session.pixels(strip)?;
        let mut same = 1;
        for _ in 1..PAGE_LOOKS {
            if same >= PAGE_STILL {
                break;
            }
            std::thread::sleep(LOOK);
            let now = self.session.pixels(strip)?;
            same = if now == before { same + 1 } else { 1 };
            before = now;
        }
        let start = Instant::now();
        let least = if self.session.composited() {
            Duration::ZERO
        } else {
            DRAWN_AGAIN
        };
        self.shape_to_nothing(area)?;
        let mut other_way = false;
        let mut last = self.session.pixels(shown)?;
        let mut same = 1;
        loop {
            std::thread::sleep(LOOK);
            let now = self.session.pixels(shown)?;
            let gone = now.part(shown, strip) != before;
            same = if now == last { same + 1 } else { 1 };
            match next(gone, same, start.elapsed(), least, other_way) {
                Next::Over(gone) => return gone.map_err(|()| NOT_TAKEN.to_owned()),
                Next::OtherWay => {
                    self.see_through()?;
                    other_way = true;
                }
                Next::Look => {}
            }
            last = now;
        }
    }

    /// The box as it was. Where that fails, once more over a new connection: a
    /// box left shaped to nothing would be on the screen and never seen again.
    /// The cover goes with this connection, if not before.
    pub(super) fn back(&self) -> Result<(), String> {
        let shaped = self.cover.get().is_some();
        self.session.put_back(self.window, shaped).or_else(|_| {
            let again = Session::open()?;
            again.put_back(self.window, shaped)
        })?;
        if let Some(cover) = self.cover.take() {
            self.session
                .x
                .destroy_window(cover)
                .map_err(failed)?
                .check()
                .map_err(failed)?;
        }
        Ok(())
    }

    fn area(&self) -> Result<Area, String> {
        let x = &self.session.x;
        let size = x.get_geometry(self.window).map_err(failed)?;
        let at = x
            .translate_coordinates(self.window, self.session.root, 0, 0)
            .map_err(failed)?;
        let size = size.reply().map_err(failed)?;
        let at = at.reply().map_err(failed)?;
        Ok(Area {
            x: at.dst_x.into(),
            y: at.dst_y.into(),
            width: size.width.into(),
            height: size.height.into(),
        })
    }

    fn see_through(&self) -> Result<(), String> {
        self.session
            .x
            .change_property32(
                PropMode::REPLACE,
                self.window,
                self.session.atoms._NET_WM_WINDOW_OPACITY,
                AtomEnum::CARDINAL,
                &[0],
            )
            .map_err(failed)?
            .check()
            .map_err(failed)
    }

    /// A box shaped to nothing takes no pointer either, and where the keyboard
    /// follows the pointer the window under it would get the keys: a cover
    /// with no pixels takes its place, which no window manager looks at. It
    /// keeps the presses on it: the root window would get them otherwise, and
    /// there some window managers do things.
    fn shape_to_nothing(&self, area: Area) -> Result<(), String> {
        let x = &self.session.x;
        let cover = x.generate_id().map_err(failed)?;
        x.create_window(
            0,
            cover,
            self.session.root,
            area.x as i16,
            area.y as i16,
            area.width as u16,
            area.height as u16,
            0,
            WindowClass::INPUT_ONLY,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .override_redirect(1)
                .event_mask(EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE),
        )
        .map_err(failed)?
        .check()
        .map_err(failed)?;
        self.cover.set(Some(cover));
        x.map_window(cover)
            .map_err(failed)?
            .check()
            .map_err(failed)?;
        // It lies outside the window: some window managers read a shape with
        // nothing in it as no shape.
        self.session.shape(
            self.window,
            &Rectangle {
                x: -10,
                y: -10,
                width: 1,
                height: 1,
            },
        )
    }
}

/// The box's [`STRIP`] on the screen, from its whole window's `area`. GTK's
/// scale is a whole number on X11: so many boxes fit in the window's width,
/// whose room around the box is far less than another.
fn strip(area: Area) -> Area {
    let scale = (area.width / crate::quick_message::BOX_WIDTH as i32).max(1);
    Area {
        x: area.x + STRIP_IN * scale,
        y: area.y + STRIP.0 * scale,
        width: area.width - 2 * STRIP_IN * scale,
        height: (STRIP.1 - STRIP.0) * scale,
    }
}

/// What the screen shows in `area`, which lies on it.
pub(super) fn pixels(area: Area) -> Result<Pixels, String> {
    Session::open()?.pixels(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_a_helper_by_the_first_common_word_it_says() {
        // Each word a number of its own, as a server gives them.
        let mut next = 0;
        let mut word = || {
            next += 1;
            next
        };
        let atoms = Atoms {
            _GTK_APPLICATION_ID: word(),
            _GTK_FRAME_EXTENTS: word(),
            _NET_ACTIVE_WINDOW: word(),
            _NET_CLIENT_LIST_STACKING: word(),
            _NET_CURRENT_DESKTOP: word(),
            _NET_FRAME_EXTENTS: word(),
            _NET_WM_DESKTOP: word(),
            _NET_WM_PID: word(),
            _NET_WM_STATE: word(),
            _NET_WM_STATE_ABOVE: word(),
            _NET_WM_STATE_HIDDEN: word(),
            _NET_WM_STATE_SKIP_TASKBAR: word(),
            _NET_WM_WINDOW_OPACITY: word(),
            _NET_WM_WINDOW_TYPE: word(),
            _NET_WM_WINDOW_TYPE_COMBO: word(),
            _NET_WM_WINDOW_TYPE_DESKTOP: word(),
            _NET_WM_WINDOW_TYPE_DIALOG: word(),
            _NET_WM_WINDOW_TYPE_DND: word(),
            _NET_WM_WINDOW_TYPE_DOCK: word(),
            _NET_WM_WINDOW_TYPE_DROPDOWN_MENU: word(),
            _NET_WM_WINDOW_TYPE_MENU: word(),
            _NET_WM_WINDOW_TYPE_NORMAL: word(),
            _NET_WM_WINDOW_TYPE_NOTIFICATION: word(),
            _NET_WM_WINDOW_TYPE_POPUP_MENU: word(),
            _NET_WM_WINDOW_TYPE_SPLASH: word(),
            _NET_WM_WINDOW_TYPE_TOOLBAR: word(),
            _NET_WM_WINDOW_TYPE_TOOLTIP: word(),
            _NET_WM_WINDOW_TYPE_UTILITY: word(),
        };
        let toolkits_own = 99;
        let normal = atoms._NET_WM_WINDOW_TYPE_NORMAL;
        let dock = atoms._NET_WM_WINDOW_TYPE_DOCK;
        assert!(!helper(&[], &atoms));
        assert!(!helper(&[normal], &atoms));
        assert!(!helper(&[atoms._NET_WM_WINDOW_TYPE_DIALOG], &atoms));
        assert!(helper(&[dock], &atoms));
        // A Qt window without a frame, one of Qt's palettes, and a window
        // that says no common word.
        assert!(!helper(&[toolkits_own, normal], &atoms));
        let palette = atoms._NET_WM_WINDOW_TYPE_UTILITY;
        assert!(helper(&[toolkits_own, palette, normal], &atoms));
        assert!(!helper(&[toolkits_own], &atoms));
    }

    #[test]
    fn a_frame_takes_in_the_title_bar_and_leaves_out_the_shadow() {
        let inside = Area {
            x: 100,
            y: 80,
            width: 800,
            height: 600,
        };
        assert_eq!(framed(inside, &[], &[]), inside);
        // The window manager's title bar and edges around the app's part.
        assert_eq!(
            framed(inside, &[2, 3, 24, 4], &[]),
            Area {
                x: 98,
                y: 56,
                width: 805,
                height: 628
            }
        );
        // An app that draws its own title bar, and room for its shadow.
        assert_eq!(
            framed(inside, &[0, 0, 0, 0], &[26, 26, 23, 29]),
            Area {
                x: 126,
                y: 103,
                width: 748,
                height: 548
            }
        );
    }

    #[test]
    fn pixels_are_read_the_way_the_server_hands_them_over() {
        let usual = Layout {
            bits: 32,
            pad: 32,
            low_first: true,
            masks: [0xff_0000, 0xff00, 0xff],
        };
        let read = usual.read(2, 1, &[3, 2, 1, 0, 6, 5, 4, 9]).unwrap();
        assert_eq!(read.rgb, [1, 2, 3, 4, 5, 6]);
        let other_end = Layout {
            low_first: false,
            ..usual
        };
        let read = other_end.read(1, 1, &[0, 1, 2, 3]).unwrap();
        assert_eq!(read.rgb, [1, 2, 3]);
        // 16 bits a pixel, and rows of odd length filled up to 4 bytes.
        let small = Layout {
            bits: 16,
            pad: 32,
            low_first: true,
            masks: [0xf800, 0x07e0, 0x001f],
        };
        let read = small.read(1, 2, &[0, 0xf8, 7, 7, 0x1f, 0, 7, 7]).unwrap();
        assert_eq!(read.rgb, [255, 0, 0, 0, 0, 255]);
        // Ten bits a colour.
        let deep = Layout {
            bits: 32,
            pad: 32,
            low_first: true,
            masks: [0x3ff0_0000, 0x000f_fc00, 0x3ff],
        };
        let read = deep.read(1, 1, &[0xff, 0x03, 0, 0]).unwrap();
        assert_eq!(read.rgb, [0, 0, 255]);

        assert_eq!(small.read(1, 2, &[0, 0xf8, 7, 7]), None);
        let few = Layout { bits: 8, ..small };
        assert_eq!(few.read(1, 1, &[0]), None);
    }

    #[test]
    fn what_a_program_says_of_its_window_never_makes_a_part_off_the_screen() {
        let screen = Area {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let inside = Area {
            x: 100,
            y: 80,
            width: 900,
            height: 700,
        };
        let most = u32::MAX;
        for sides in [
            [1_048_476, 2_147_483_848, 0, 0],
            [0, 0, 1_048_476, 2_147_483_848],
            [most; 4],
            [i32::MAX as u32; 4],
        ] {
            for area in [
                framed(inside, &[], &sides),
                framed(inside, &sides, &[]),
                framed(inside, &sides, &sides),
            ] {
                if let Some(part) = area.clipped(screen) {
                    assert_eq!(part.clipped(screen), Some(part), "{sides:?}");
                    assert!(part.width <= 1920 && part.height <= 1080, "{sides:?}");
                }
            }
        }
    }

    #[test]
    fn a_picture_waits_until_the_box_is_gone_and_nothing_changes() {
        let ms = Duration::from_millis;
        let none = Duration::ZERO;
        assert_eq!(next(false, 9, ms(48), none, false), Next::Look);
        assert_eq!(next(true, STILL - 1, ms(48), none, false), Next::Look);
        assert_eq!(next(true, STILL, ms(48), none, false), Next::Over(Ok(())));
        // With no compositor the place may be empty still.
        assert_eq!(next(true, 9, ms(190), DRAWN_AGAIN, false), Next::Look);
        assert_eq!(
            next(true, 9, ms(200), DRAWN_AGAIN, false),
            Next::Over(Ok(()))
        );
        // Still there: the other way as well, once.
        assert_eq!(next(false, 9, OTHER_WAY, none, false), Next::OtherWay);
        assert_eq!(next(false, 9, ms(300), none, true), Next::Look);
        assert_eq!(next(true, 1, ms(300), none, false), Next::Look);
        // Enough waited: something moves in the place, or the box never went.
        assert_eq!(next(true, 1, ENOUGH, none, true), Next::Over(Ok(())));
        assert_eq!(next(false, 9, ENOUGH, none, true), Next::Over(Err(())));
    }

    #[test]
    fn the_strip_is_the_same_part_of_the_box_at_every_scale() {
        // The window with its room for the shadow, and the box alone; the
        // last one drawn past the screen's left side, which changes nothing.
        for (x, width) in [(300, 672), (300, 616), (-200, 672)] {
            for scale in [1, 2, 3] {
                let window = Area {
                    x,
                    y: 90,
                    width: width * scale,
                    height: 164 * scale,
                };
                let expected = Area {
                    x: x + 52 * scale,
                    y: 90 + 20 * scale,
                    width: (width - 104) * scale,
                    height: 16 * scale,
                };
                assert_eq!(strip(window), expected);
            }
        }
    }
}
