//! X11: what the window manager says of the windows, the pixels of the
//! screen, and how the box is out of them for an instant. Nothing here asks
//! another app: only the X server, for what it or the window manager holds.

use gtk::gio;
use gtk::gio::prelude::AppInfoExt;
use x11rb::connection::Connection;
use x11rb::cookie::Cookie;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, GetPropertyReply, ImageFormat, ImageOrder, Window,
};
use x11rb::rust_connection::RustConnection;

use super::{Area, Listed, NOT_TAKEN};

mod layout;
mod listing;
mod own;

use layout::{Layout, Shown};
pub(super) use own::Own;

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

    /// What the screen shows in `area`, which lies on it.
    fn shown(&self, area: Area) -> Result<Shown, String> {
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
        let layout = Layout {
            bits: format.bits_per_pixel.into(),
            pad: format.scanline_pad.into(),
            low_first: setup.image_byte_order == ImageOrder::LSB_FIRST,
            masks: [colours.red_mask, colours.green_mask, colours.blue_mask],
        };
        Ok(Shown {
            layout,
            area,
            data: image.data,
        })
    }
}

/// Whether a picture can be taken here: not under Wayland, where the X
/// server knows only the few windows of old apps, and shows none of the rest.
pub(super) fn takes_pictures() -> bool {
    !crate::quick_message::shortcut::this_session_holds_none()
}

/// The window that has the front, or 0, and the windows a person sees, as the
/// box, `own`, is about to come over them. The box loses a shape that a picture
/// left on it.
#[cfg(not(test))]
pub(super) fn front(own: isize) -> Result<(isize, Vec<Listed>), String> {
    let session = Session::open()?;
    if let Err(error) = own::before_it_comes(&session, own as Window) {
        eprintln!("[quick-message] the box may keep a shape of its own: {error}");
    }
    let front = session.ask(session.root, session.atoms._NET_ACTIVE_WINDOW);
    let front = numbers(front).first().map_or(0, |id| *id as isize);
    Ok((front, listing::listed(&session, own)?))
}

/// The windows a person sees, from the front to the back, without `own`.
pub(super) fn listed(own: isize) -> Result<Vec<Listed>, String> {
    listing::listed(&Session::open()?, own)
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
