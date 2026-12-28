//! macOS: the quick message box as a panel (#3098). A window whose app comes
//! to the front cannot join another app's full-screen desktop: the box was
//! not seen there and still took the keys. A panel that leaves its app where
//! it is shows over a full-screen app, takes the keys, and leaves that app in
//! front.
//!
//! The box is built as an ordinary window and given a panel's class and style
//! here. It gets its first class back before it is destroyed: macOS 15 and 27
//! stop the app when a window is destroyed under a class it was not made
//! with.
//!
//! macOS does not tell such a panel that it lost the keys when the person
//! goes to another app, and may tell it so while the keys still arrive. So
//! on macOS the box does not ask its window who has the keys. It is told
//! where the person is from what is seen here: a press in another program,
//! another app coming to the front, a key or a press in the box itself. A
//! helper of the system, such as the emoji picker, may take the front for a
//! moment: the person is still in the box, and it gets the keys back after.

#[cfg(all(target_os = "macos", not(test)))]
mod files;
#[cfg(all(target_os = "macos", not(test)))]
mod system;

#[cfg(all(target_os = "macos", not(test)))]
pub(super) use files::open_on as open_files_on;
#[cfg(all(target_os = "macos", not(test)))]
pub(super) use system::{
    app_is_hidden, close_files, come_forward, in_front_now, on_the_desktop_in_front, take_keys,
    turn, watch, Panel,
};

/// Whose window was pressed, or who came to the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// This app. Its own windows say when they take the keys.
    Own,
    /// An app the person may go to, one with no place in the Dock included.
    App,
    /// A program of the system with no place in the Dock, or an input method:
    /// the emoji picker, a permission's question, Spotlight, the Dock itself.
    /// The person comes back from it to where they were.
    Helper,
}

impl Owner {
    /// Another program by what the system says of it: whether it has a place
    /// in the Dock (`regular`), where it is installed, and whether it is one
    /// of this app's own helpers (`own_helper`, such as Dure Dictation).
    pub(super) fn of(regular: bool, path: Option<&str>, own_helper: bool) -> Self {
        let helps = |path: &str| path.starts_with("/System/") || path.contains("/Input Methods/");
        if !regular && (own_helper || path.is_some_and(helps)) {
            Self::Helper
        } else {
            Self::App
        }
    }
}

/// Whether a press outside the box means the person left it. `owner` is
/// `None` when the system names no app for what was pressed: that is
/// somewhere else too.
pub(super) fn press_leaves(owner: Option<Owner>) -> bool {
    !matches!(owner, Some(Owner::Own | Owner::Helper))
}

/// What a program coming to the front says of a person who was in the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Came {
    /// They went to it.
    Left,
    /// They are where they were.
    Stays,
    /// A helper gave the front back to the app the box shows over: the keys
    /// belong to the box again.
    Back,
}

/// Who has the front, followed from when the first box is made.
#[derive(Debug, Default)]
pub(super) struct Front {
    /// Who had it last that is no helper, by its process.
    last: Option<(Owner, i32)>,
    /// A helper has the front now, over that one.
    helper: bool,
    /// The app that gets the front when the box hides with the person in it.
    back: Option<i32>,
}

impl Front {
    /// `owner` came to the front, as the process `pid`.
    pub(super) fn came(&mut self, owner: Owner, pid: i32) -> Came {
        if owner == Owner::Helper {
            self.helper = true;
            return Came::Stays;
        }
        let helper = std::mem::take(&mut self.helper);
        let prev = self.last.replace((owner, pid));
        let same = prev == Some((owner, pid));
        let back = self.back;
        if owner == Owner::App {
            self.back = Some(pid);
        }
        match owner {
            _ if helper
                && (same || (matches!(prev, Some((Owner::Own, _))) && back == Some(pid))) =>
            {
                Came::Back
            }
            // The one that has the front already says so again: the word of a
            // switch made just before the box showed comes late.
            _ if same => Came::Stays,
            Owner::Own => Came::Stays,
            Owner::App | Owner::Helper => Came::Left,
        }
    }

    /// Whether a helper currently holds the front over this app (after the
    /// box showed over it or a click in the box brought this app forward).
    pub(super) fn helper_over_own(&self) -> bool {
        self.helper && matches!(self.last, Some((Owner::Own, _)))
    }

    /// The box is about to show over what has the front now. Over one of this
    /// app's own windows, no other app gets the front back.
    pub(super) fn box_shows(&mut self) {
        if matches!(self.last, Some((Owner::Own, _))) {
            self.back = None;
        }
    }

    /// The app that gets the front when the box hides with the person in it.
    pub(super) fn back(&self) -> Option<i32> {
        self.back
    }
}

/// Whether a window made with `made` bytes can take a class whose objects
/// have `panel` bytes: a larger class would read past the window's memory.
pub(super) fn fits(panel: usize, made: usize) -> bool {
    panel <= made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_on_another_app_or_on_nothing_the_system_names_leaves_the_box() {
        assert!(press_leaves(Some(Owner::App)));
        assert!(press_leaves(None));
    }

    #[test]
    fn a_press_on_a_helper_of_the_system_or_on_the_app_itself_stays_in_the_box() {
        assert!(!press_leaves(Some(Owner::Helper)));
        assert!(!press_leaves(Some(Owner::Own)));
    }

    #[test]
    fn only_a_program_of_the_system_or_an_input_method_or_own_helper_is_a_helper() {
        let helpers = [
            "/System/Library/Input Methods/CharacterPalette.app",
            "/System/Library/CoreServices/UserNotificationCenter.app",
            "/Library/Input Methods/Other.app",
            "/Users/someone/Library/Input Methods/Other.app",
        ];
        for path in helpers {
            assert_eq!(Owner::of(false, Some(path), false), Owner::Helper, "{path}");
        }
        // This app's own background helper (such as Dure Dictation.app) runs
        // from outside /System/, and is still a helper.
        assert_eq!(
            Owner::of(
                false,
                Some("/Users/someone/.dure/dictation/helper/Dure Dictation.app"),
                true,
            ),
            Owner::Helper
        );
        assert_eq!(Owner::of(false, None, true), Owner::Helper);
        // A regular app in the Dock is never a helper.
        assert_eq!(
            Owner::of(
                true,
                Some("/Users/someone/.dure/dictation/helper/Dure Dictation.app"),
                true,
            ),
            Owner::App
        );
        // An app that only lives in the menu bar has windows to go to.
        assert_eq!(
            Owner::of(false, Some("/Applications/Menu Notes.app"), false),
            Owner::App
        );
        assert_eq!(Owner::of(false, None, false), Owner::App);
        assert_eq!(
            Owner::of(true, Some("/System/Applications/TextEdit.app"), false),
            Owner::App
        );
    }

    /// The front once `owner`, as the process `pid`, has it.
    fn over(owner: Owner, pid: i32) -> Front {
        let mut front = Front::default();
        front.came(owner, pid);
        front
    }

    #[test]
    fn another_app_coming_to_the_front_leaves_the_box_and_this_one_does_not() {
        let mut front = over(Owner::App, 1);
        assert_eq!(front.came(Owner::App, 2), Came::Left);
        assert_eq!(front.came(Owner::App, 1), Came::Left);
        // Told late that the app it shows over came to the front.
        assert_eq!(front.came(Owner::App, 1), Came::Stays);
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
    }

    #[test]
    fn a_helper_that_takes_the_front_and_gives_it_back_gives_the_box_its_keys_back() {
        let mut front = over(Owner::App, 1);
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert_eq!(front.came(Owner::App, 1), Came::Back);
        // Only the helper's own return counts, once.
        assert_eq!(front.came(Owner::App, 1), Came::Stays);
        // The same over this app, which a click in the box brings forward.
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert_eq!(front.came(Owner::Helper, 6), Came::Stays);
        assert_eq!(front.came(Owner::Own, 9), Came::Back);
    }

    #[test]
    fn a_helper_returning_to_the_app_under_a_clicked_box_gives_the_box_its_keys_back_without_hijacking_spotlight(
    ) {
        // Clicked in the box over App 1 (Own came forward), then a permission
        // prompt took the front and gave it back to App 1.
        let mut front = over(Owner::App, 1);
        front.box_shows();
        assert!(!front.helper_over_own());
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert!(front.helper_over_own());
        assert_eq!(front.came(Owner::App, 1), Came::Back);
        assert!(!front.helper_over_own());
        // Going from that helper to a third app still leaves the box.
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert_eq!(front.came(Owner::App, 2), Came::Left);
        // Over App 1, opening Spotlight (Helper) and launching this app's main
        // window must not treat Own as a helper dismissal back to the box.
        let mut front = over(Owner::App, 1);
        front.box_shows();
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert!(!front.helper_over_own());
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
        // Shown over this app directly (back cleared), returning to another app leaves it.
        let mut front = over(Owner::App, 1);
        assert_eq!(front.came(Owner::Own, 9), Came::Stays);
        front.box_shows();
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert!(front.helper_over_own());
        assert_eq!(front.came(Owner::App, 1), Came::Left);
    }

    #[test]
    fn going_from_a_helper_to_a_third_app_leaves_the_box() {
        let mut front = over(Owner::App, 1);
        assert_eq!(front.came(Owner::Helper, 5), Came::Stays);
        assert_eq!(front.came(Owner::App, 2), Came::Left);
        // With no word of what was under the helper, any app counts as another.
        let mut unknown = over(Owner::Helper, 5);
        assert_eq!(unknown.came(Owner::App, 1), Came::Left);
    }

    #[test]
    fn a_box_shown_while_a_helper_has_the_front_knows_the_app_under_it() {
        let mut front = over(Owner::App, 1);
        front.came(Owner::Helper, 5);
        front.box_shows();
        assert_eq!(front.back(), Some(1));
        assert_eq!(front.came(Owner::App, 1), Came::Back);
        // And going on to another app from there leaves it.
        front.came(Owner::Helper, 5);
        assert_eq!(front.came(Owner::App, 2), Came::Left);
    }

    #[test]
    fn the_front_goes_back_to_the_last_other_app_unless_the_box_shows_over_this_one() {
        let mut front = over(Owner::App, 1);
        front.box_shows();
        // They went to another app, then clicked into the box they had left.
        front.came(Owner::App, 2);
        front.came(Owner::Own, 9);
        assert_eq!(front.back(), Some(2));
        front.box_shows();
        assert_eq!(front.back(), None);
    }

    #[test]
    fn a_window_takes_only_a_class_that_is_no_larger_than_it_was_made() {
        assert!(fits(456, 456));
        assert!(fits(456, 472));
        assert!(!fits(472, 456));
    }
}
