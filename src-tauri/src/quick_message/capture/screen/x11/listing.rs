//! The windows a person sees, from what the server and the window manager say
//! of each.

use x11rb::cookie::Cookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, GetGeometryReply, GetWindowAttributesReply, MapState,
    TranslateCoordinatesReply, Window,
};
use x11rb::rust_connection::RustConnection;

use super::super::{Area, Listed};
use super::{failed, numbers, Atoms, Held, Session};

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

impl<'a> Asked<'a> {
    fn of(session: &'a Session, id: Window) -> Result<Self, ConnectionError> {
        let (x, atoms) = (&session.x, &session.atoms);
        Ok(Self {
            id,
            shown: x.get_window_attributes(id)?,
            size: x.get_geometry(id)?,
            at: x.translate_coordinates(id, session.root, 0, 0)?,
            state: session.ask(id, atoms._NET_WM_STATE),
            desktop: session.ask(id, atoms._NET_WM_DESKTOP),
            kinds: session.ask(id, atoms._NET_WM_WINDOW_TYPE),
            owner: session.ask(id, AtomEnum::WM_TRANSIENT_FOR),
            drawn: session.ask(id, atoms._NET_FRAME_EXTENTS),
            shadow: session.ask(id, atoms._GTK_FRAME_EXTENTS),
        })
    }

    /// None for a window that is gone.
    fn said(self) -> Option<Said> {
        let (size, at) = (self.size.reply().ok()?, self.at.reply().ok()?);
        Some(Said {
            id: self.id,
            mapped: self.shown.reply().ok()?.map_state == MapState::VIEWABLE,
            inside: Area {
                x: at.dst_x.into(),
                y: at.dst_y.into(),
                width: size.width.into(),
                height: size.height.into(),
            },
            state: numbers(self.state),
            desktop: numbers(self.desktop),
            kinds: numbers(self.kinds),
            owner: numbers(self.owner),
            drawn: numbers(self.drawn),
            shadow: numbers(self.shadow),
        })
    }
}

/// What the server, the window manager and the app itself say of a window.
#[derive(Clone)]
struct Said {
    id: Window,
    mapped: bool,
    /// The app's own part of it, on the screen.
    inside: Area,
    state: Vec<u32>,
    /// The workspace it is on.
    desktop: Vec<u32>,
    kinds: Vec<u32>,
    owner: Vec<u32>,
    drawn: Vec<u32>,
    shadow: Vec<u32>,
}

/// The windows on the screen from the front to the back, without `own`. None
/// where no window manager lists them, which is not the same as a server that
/// does not answer. Everything is asked before any answer is waited for: the
/// server may be another computer.
pub(super) fn listed(session: &Session, own: isize) -> Result<Vec<Listed>, String> {
    let atoms = &session.atoms;
    let stacked = session
        .x
        .get_property(
            false,
            session.root,
            atoms._NET_CLIENT_LIST_STACKING,
            AtomEnum::ANY,
            0,
            4096,
        )
        .map_err(failed)?
        .reply()
        .map_err(failed)?;
    let stacked = stacked.value32().map(Iterator::collect).unwrap_or_default();
    let desktop = session.ask(session.root, atoms._NET_CURRENT_DESKTOP);
    let asked: Vec<Asked> = from_the_front(stacked, own)
        .map(|window| Asked::of(session, window))
        .collect::<Result<_, _>>()
        .map_err(failed)?;
    let desktop = numbers(desktop).first().copied();
    let said: Vec<Said> = asked.into_iter().filter_map(Asked::said).collect();
    Ok(before_the_wallpaper(&said, atoms)
        .iter()
        .filter_map(|said| seen(said, atoms, desktop, session.whole()))
        .collect())
}

/// Window managers list the windows from the back to the front.
fn from_the_front(stacked: Vec<Window>, own: isize) -> impl Iterator<Item = Window> {
    let others = move |window: &Window| *window as isize != own;
    stacked.into_iter().rev().filter(others)
}

/// The windows, from the front to the back, that no window of the desktop
/// itself, its wallpaper and icons, lies over. While KDE shows the desktop,
/// it puts that one over the apps' windows and says of none that it is hidden.
fn before_the_wallpaper<'a>(said: &'a [Said], atoms: &Atoms) -> &'a [Said] {
    let wallpaper = said
        .iter()
        .position(|said| said.kinds.contains(&atoms._NET_WM_WINDOW_TYPE_DESKTOP));
    &said[..wallpaper.unwrap_or(said.len())]
}

/// A window as far as it shows on the `screen`, or none where it does not.
/// `desktop`: the workspace the person is on.
fn seen(said: &Said, atoms: &Atoms, desktop: Option<u32>, screen: Area) -> Option<Listed> {
    /// On every workspace.
    const ALL: u32 = u32::MAX;
    let elsewhere = said
        .desktop
        .first()
        .zip(desktop)
        .is_some_and(|(on, desktop)| *on != ALL && *on != desktop);
    if !said.mapped || elsewhere || said.state.contains(&atoms._NET_WM_STATE_HIDDEN) {
        return None;
    }
    // Some window managers keep every dialog off the taskbar.
    let dialog = said.owner.first().is_some_and(|it| *it != x11rb::NONE);
    let off_the_taskbar = said.state.contains(&atoms._NET_WM_STATE_SKIP_TASKBAR) && !dialog;
    Some(Listed {
        id: said.id as isize,
        helper: helper(&said.kinds, atoms),
        aside: off_the_taskbar || said.state.contains(&atoms._NET_WM_STATE_ABOVE),
        area: framed(said.inside, &said.drawn, &said.shadow).clipped(screen)?,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn atoms() -> Atoms {
        // Each word a number of its own, as a server gives them.
        let mut next = 0;
        let mut word = || {
            next += 1;
            next
        };
        Atoms {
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
        }
    }

    const SCREEN: Area = Area {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    fn said(id: Window) -> Said {
        Said {
            id,
            mapped: true,
            inside: Area {
                x: 100,
                y: 80,
                width: 800,
                height: 600,
            },
            state: Vec::new(),
            desktop: vec![1],
            kinds: Vec::new(),
            owner: Vec::new(),
            drawn: Vec::new(),
            shadow: Vec::new(),
        }
    }

    #[test]
    fn the_windows_come_from_the_front_to_the_back_without_the_box() {
        let list = |stacked: &[Window], own| -> Vec<Window> {
            from_the_front(stacked.to_vec(), own).collect()
        };
        assert_eq!(list(&[11, 12, 13, 14], 14), [13, 12, 11]);
        assert_eq!(list(&[11, 14, 12], 14), [12, 11]);
        assert!(list(&[], 14).is_empty());
    }

    #[test]
    fn a_window_behind_the_desktops_own_is_not_seen() {
        let atoms = atoms();
        let wallpaper = |id| Said {
            kinds: vec![atoms._NET_WM_WINDOW_TYPE_DESKTOP],
            ..said(id)
        };
        let ids = |said: &[Said]| -> Vec<Window> {
            before_the_wallpaper(said, &atoms)
                .iter()
                .map(|said| said.id)
                .collect()
        };
        // Each display has one, behind every window.
        let usual = [said(3), said(4), wallpaper(1), wallpaper(2)];
        assert_eq!(ids(&usual), [3, 4]);
        // KDE shows the desktop: only what comes after that is before it.
        assert!(ids(&[wallpaper(1), wallpaper(2), said(3), said(4)]).is_empty());
        assert_eq!(ids(&[said(5), wallpaper(1), wallpaper(2), said(3)]), [5]);
        // A window manager without one.
        assert_eq!(ids(&[said(3), said(4)]), [3, 4]);
    }

    #[test]
    fn only_a_window_that_shows_on_the_persons_workspace_is_listed() {
        let atoms = atoms();
        let on = |said: Said, desktop| seen(&said, &atoms, desktop, SCREEN).is_some();
        assert!(on(said(3), Some(1)));
        // Another workspace; every one; and a window manager without any.
        assert!(!on(said(3), Some(0)));
        let everywhere = Said {
            desktop: vec![u32::MAX],
            ..said(3)
        };
        assert!(on(everywhere, Some(0)));
        assert!(on(said(3), None));
        let nowhere_said = Said {
            desktop: Vec::new(),
            ..said(3)
        };
        assert!(on(nowhere_said, Some(0)));
        // Hidden, as a minimized one is; not mapped; and past the edge.
        let hidden = Said {
            state: vec![atoms._NET_WM_STATE_ABOVE, atoms._NET_WM_STATE_HIDDEN],
            ..said(3)
        };
        assert!(!on(hidden, Some(1)));
        let unmapped = Said {
            mapped: false,
            ..said(3)
        };
        assert!(!on(unmapped, Some(1)));
        let past = Said {
            inside: Area {
                x: 1920,
                ..said(3).inside
            },
            ..said(3)
        };
        assert!(!on(past, Some(1)));
    }

    #[test]
    fn a_window_that_stays_on_top_or_off_the_taskbar_is_aside_and_a_dialog_is_not() {
        let atoms = atoms();
        let aside = |state: &[Atom], owner: &[u32]| {
            let said = Said {
                state: state.to_vec(),
                owner: owner.to_vec(),
                ..said(3)
            };
            seen(&said, &atoms, Some(1), SCREEN).unwrap().aside
        };
        let (above, off) = (atoms._NET_WM_STATE_ABOVE, atoms._NET_WM_STATE_SKIP_TASKBAR);
        assert!(!aside(&[], &[]));
        assert!(aside(&[above], &[]));
        assert!(aside(&[off], &[]));
        // A dialog off the taskbar, unless it says so of no window.
        assert!(!aside(&[off], &[7]));
        assert!(aside(&[off], &[x11rb::NONE]));
        assert!(aside(&[off, above], &[7]));
    }

    #[test]
    fn a_window_is_a_helper_by_the_first_common_word_it_says() {
        let atoms = atoms();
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
    fn what_a_program_says_of_its_window_never_makes_a_part_off_the_screen() {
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
                if let Some(part) = area.clipped(SCREEN) {
                    assert_eq!(part.clipped(SCREEN), Some(part), "{sides:?}");
                    assert!(part.width <= 1920 && part.height <= 1080, "{sides:?}");
                }
            }
        }
    }
}
