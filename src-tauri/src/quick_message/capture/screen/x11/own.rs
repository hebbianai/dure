//! The box's window, out of what the screen shows for an instant.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    AtomEnum, ClipOrdering, ConnectionExt as _, CreateWindowAux, EventMask, MapState, PropMode,
    Rectangle, Window, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::super::{Area, Pixels, NOT_TAKEN};
use super::{failed, Session, Shown};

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
/// How long a compositor that is late gets, for each step on the way back.
const LATE: Duration = Duration::from_secs(2);

/// It lies outside the window: some window managers read a shape with nothing
/// in it as no shape.
const NOTHING: Rectangle = Rectangle {
    x: -10,
    y: -10,
    width: 1,
    height: 1,
};
/// Larger than any window.
const WHOLE: Rectangle = Rectangle {
    x: 0,
    y: 0,
    width: i16::MAX as u16,
    height: i16::MAX as u16,
};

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
pub(in super::super) struct Own {
    session: Session,
    window: Window,
    /// Takes the pointer while the box is shaped to nothing.
    cover: Cell<Option<Window>>,
    /// The box's strip, and what it shows with the box there.
    there: RefCell<Option<(Area, Pixels)>>,
}

impl Own {
    pub(in super::super) fn new(id: isize) -> Result<Self, String> {
        Ok(Self {
            session: Session::open()?,
            window: id as Window,
            cover: Cell::new(None),
            there: RefCell::new(None),
        })
    }

    /// What the screen shows in `area`, which lies on it.
    pub(in super::super) fn shown(&self, area: Area) -> Result<Shown, String> {
        self.session.shown(area)
    }

    /// Out of what the screen shows, once this answers.
    pub(in super::super) fn away(&self) -> Result<(), String> {
        let area = self.area()?;
        // A window made too low to hold the strip is not looked for.
        let shown = area.clipped(self.session.whole());
        let strip = shown.and_then(|shown| strip(area).clipped(shown));
        let (Some(shown), Some(strip)) = (shown, strip) else {
            return Err(NOT_TAKEN.to_owned());
        };
        // What the press changed in the box's page is drawn first, so that
        // what changes next is the box going.
        let mut before = self.pixels(strip)?;
        let mut same = 1;
        for _ in 1..PAGE_LOOKS {
            if same >= PAGE_STILL {
                break;
            }
            std::thread::sleep(LOOK);
            let now = self.pixels(strip)?;
            same = if now == before { same + 1 } else { 1 };
            before = now;
        }
        let start = Instant::now();
        let least = if self.session.composited() {
            Duration::ZERO
        } else {
            DRAWN_AGAIN
        };
        self.there.replace(Some((strip, before.clone())));
        self.shape_to_nothing(area)?;
        let mut other_way = false;
        let mut last = self.pixels(shown)?;
        let mut same = 1;
        loop {
            std::thread::sleep(LOOK);
            let now = self.pixels(shown)?;
            let in_strip = now.part(shown, strip).ok_or(NOT_TAKEN)?;
            let gone = in_strip != before;
            same = if now == last { same + 1 } else { 1 };
            match next(gone, same, start.elapsed(), least, other_way) {
                Next::Over(Ok(())) => return Ok(()),
                Next::Over(Err(())) => return Err(NOT_TAKEN.to_owned()),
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
    pub(in super::super) fn back(&self) -> Result<(), String> {
        let shaped = self.cover.get().is_some();
        self.put_back(&self.session, shaped)
            .or_else(|_| self.put_back(&Session::open()?, shaped))?;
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

    /// The box's window drawn whole again, where it was `shaped` to nothing.
    ///
    /// Each step waits for the screen to show the one before it. Mutter draws
    /// nothing of a window that goes from the empty shape to none with no
    /// frame in between, though it has the keys. The whole one in between
    /// can't stay either: Mutter doesn't draw what the box then grows by.
    fn put_back(&self, session: &Session, shaped: bool) -> Result<(), String> {
        let there = self.there.borrow();
        let there = there.as_ref().filter(|_| shaped);
        // A compositor that was late for the picture still has the box to
        // take away.
        let gone = there.and_then(|(strip, there)| {
            let gone = self.look(session, *strip, |now| now != there).ok()?;
            gone.0.then_some(gone.1)
        });
        let seen = session
            .x
            .delete_property(self.window, session.atoms._NET_WM_WINDOW_OPACITY)
            .map_err(failed)
            .and_then(|asked| asked.check().map_err(failed));
        if shaped {
            self.shape(session, WHOLE)?;
        }
        if let (Some((strip, there)), Some(gone)) = (there, gone) {
            let (back, now) = self.look(session, *strip, |now| now == there)?;
            // Its page may have changed meanwhile: it is not what was there,
            // nor what was under it.
            if back || now != gone {
                shapeless(session, self.window)?;
            }
        }
        seen
    }

    /// Looks at the box's `strip` until it shows what was waited for, and says
    /// whether it did and what it showed last. A box that the person closed
    /// meanwhile is waited for no longer: it is drawn anew when it next comes.
    fn look(
        &self,
        session: &Session,
        strip: Area,
        waited_for: impl Fn(&Pixels) -> bool,
    ) -> Result<(bool, Pixels), String> {
        let start = Instant::now();
        loop {
            let now = session.shown(strip)?.pixels()?;
            if waited_for(&now) || !on_screen(session, self.window)? {
                return Ok((true, now));
            }
            if start.elapsed() >= LATE {
                return Ok((false, now));
            }
            std::thread::sleep(LOOK);
        }
    }

    fn pixels(&self, area: Area) -> Result<Pixels, String> {
        self.session.shown(area)?.pixels()
    }

    fn shape(&self, session: &Session, shape: Rectangle) -> Result<(), String> {
        session
            .x
            .shape_rectangles(
                SO::SET,
                SK::BOUNDING,
                ClipOrdering::UNSORTED,
                self.window,
                0,
                0,
                &[shape],
            )
            .map_err(failed)?
            .check()
            .map_err(failed)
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
        self.shape(&self.session, NOTHING)
    }
}

/// As the box is about to come: takes off the [`WHOLE`] shape that a picture
/// left on it where the compositor was too late ([`Own::put_back`]). A box that
/// is on the screen keeps it, for the reason given there; one that comes is
/// drawn anew. [`NOTHING`] is of a picture being taken now, which puts the box
/// back itself.
#[cfg(not(test))]
pub(super) fn before_it_comes(session: &Session, own: Window) -> Result<(), String> {
    let shape = session.x.shape_query_extents(own).map_err(failed)?;
    let on_screen = on_screen(session, own)?;
    let shape = shape.reply().map_err(failed)?;
    let size = (
        shape.bounding_shape_extents_width,
        shape.bounding_shape_extents_height,
    );
    if shape.bounding_shaped && size == (WHOLE.width, WHOLE.height) && !on_screen {
        shapeless(session, own)?;
    }
    Ok(())
}

/// `window` with no shape of its own any more: all of it is drawn, however
/// large it grows.
fn shapeless(session: &Session, window: Window) -> Result<(), String> {
    session
        .x
        .shape_mask(SO::SET, SK::BOUNDING, window, 0, 0, x11rb::NONE)
        .map_err(failed)?
        .check()
        .map_err(failed)
}

fn on_screen(session: &Session, window: Window) -> Result<bool, String> {
    let asked = session.x.get_window_attributes(window).map_err(failed)?;
    Ok(asked.reply().map_err(failed)?.map_state == MapState::VIEWABLE)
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

#[cfg(test)]
mod tests {
    use super::*;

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
