//! Who a connection belongs to, and how many each may have at a time.
//!
//! A link serves a fixed number of connections. Whoever has proved nothing yet
//! shares a pool of its own, in which the oldest goes when a new one comes: a
//! stranger who dials and says nothing holds up nobody. Once a caller has proved
//! who it is, its connection counts against what that kind of caller has.
//!
//! Members have places that nobody else can take. Whoever is not a member, or not
//! any more, or not yet, stands aside: in places of their own, and few of them. The
//! organizations of one link share both kinds, and each has some of either that no
//! other can take ([`FLOOR`], [`FLOOR_ASIDE`]).

use std::collections::BTreeMap;

/// Who a connection belongs to, once proved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Holder {
    class: Class,
    /// The organization, and empty for a phone.
    organization: String,
    /// The device or the invite.
    id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Phone,
    Team(TeamPlace),
}

/// Which places of an organization a caller takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamPlace {
    /// A member's device.
    Member,
    /// A device whose join waits for the owner, or was refused. Whoever holds a
    /// link gets this far alone, so it is no member's place.
    Waiting,
    /// A device whose person was removed or left. It is still told so, and may
    /// read the log up to then, but not from the members' places.
    Removed,
    /// Whoever holds an invite.
    Join,
}

/// How many connections at a time.
struct Share {
    /// One device or invite.
    each: usize,
    /// All of its class, in one organization.
    together: usize,
}

impl Class {
    fn share(self) -> Share {
        let (each, together) = match self {
            // As many as the hub has always served. One phone may use them all.
            Self::Phone => (PHONES.main, PHONES.main),
            // A watch, and the calls of an app that is being used. How many an
            // organization has follows from what is kept for the others.
            Self::Team(TeamPlace::Member) => (8, TEAM.main),
            // It asks one thing at a time, every few seconds.
            Self::Team(TeamPlace::Waiting) => (1, 4),
            Self::Team(TeamPlace::Removed) => (1, 2),
            // One join for an invite and two for an organization (9.2), so whoever
            // holds a link keeps no member out.
            Self::Team(TeamPlace::Join) => (1, 2),
        };
        Share { each, together }
    }

    /// Whether it has the places on the side, and not the main ones.
    fn stands_aside(self) -> bool {
        match self {
            Self::Phone | Self::Team(TeamPlace::Member) => false,
            Self::Team(TeamPlace::Waiting | TeamPlace::Removed | TeamPlace::Join) => true,
        }
    }
}

impl Holder {
    pub(super) fn phone(device: &str) -> Self {
        Self {
            class: Class::Phone,
            organization: String::new(),
            id: device.to_string(),
        }
    }

    pub(super) fn team(place: TeamPlace, organization: &str, id: &str) -> Self {
        Self {
            class: Class::Team(place),
            organization: organization.to_string(),
            id: id.to_string(),
        }
    }

    /// Whether it has the places on the side.
    pub(super) fn stands_aside(&self) -> bool {
        self.class.stands_aside()
    }

    /// Whether this is the device `id` of `organization`, let in as a member or while
    /// its join waited. One that was let in as removed is there to be told so.
    pub(super) fn is_of(&self, organization: &str, id: &str) -> bool {
        let let_in = matches!(
            self.class,
            Class::Team(TeamPlace::Member | TeamPlace::Waiting)
        );
        let_in && self.organization == organization && self.id == id
    }

    /// Whether this one has a place beside `others`.
    fn fits_beside<'a>(&self, others: impl Iterator<Item = &'a Self>) -> bool {
        let share = self.class.share();
        let (mut own, mut together) = (0, 0);
        for other in others
            .filter(|other| other.class == self.class && other.organization == self.organization)
        {
            together += 1;
            own += usize::from(other.id == self.id);
        }
        own < share.each && together < share.together
    }
}

/// How many connections one link has.
#[derive(Clone, Copy, Debug)]
pub(super) struct Budget {
    /// Those that have proved nothing yet. The oldest makes room for a new one.
    pub(super) unproved: usize,
    /// The phones, or the members of all organizations together.
    pub(super) main: usize,
    /// Everyone else who proved who they are, of all organizations together.
    pub(super) aside: usize,
}

/// The phones' listener, and their relay link.
pub(super) const PHONES: Budget = Budget {
    unproved: 8,
    main: 8,
    aside: 0,
};

/// The team link. One organization's joins, waiting and removed devices fit.
pub(super) const TEAM: Budget = Budget {
    unproved: 12,
    main: 32,
    aside: 8,
};

/// How many members' places of the link are each organization's own. They are kept
/// free while it does not use them, for as many organizations as [`TEAM`] has room
/// for. While only one is hosted, they are kept for a second one too. When more are
/// hosted than there is room for, or one is added while the others are full, its
/// places come as theirs are given back.
const FLOOR: usize = 4;

/// The same of the places aside, so that whoever holds one organization's link can't
/// keep everyone from joining another. An organization alone has them all, and there
/// is room for four. With more, each has at most this many, whoever comes first.
const FLOOR_ASIDE: usize = 2;

/// Connections that were let go and whose threads have not ended yet. This many
/// members' have given their places up already. Any more of them, and everyone else's,
/// keep theirs until they have ended, so that whoever comes back again and again uses
/// up no more threads than places.
pub(super) const LEAVING: usize = 4;

impl Budget {
    /// How many threads may serve connections, which bounds everything else. A
    /// connection that can't be let go, because the gate is still judging it,
    /// keeps its thread.
    pub(super) const fn threads(self) -> usize {
        self.unproved + self.main + self.aside + LEAVING
    }

    /// Whether `holder` has a place beside those who hold one, when the link serves
    /// `hosted` organizations.
    pub(super) fn has_room<'a>(
        self,
        holder: &Holder,
        held: impl Iterator<Item = &'a Holder> + Clone,
        hosted: usize,
    ) -> bool {
        let aside = holder.class.stands_aside();
        let limit = if aside { self.aside } else { self.main };
        let beside = held
            .clone()
            .filter(|other| other.class.stands_aside() == aside);
        let kept = match holder.class {
            Class::Phone => 0,
            Class::Team(TeamPlace::Member) => {
                kept_from(holder, beside.clone(), hosted.max(2), FLOOR)
            }
            Class::Team(_) => kept_from(holder, beside.clone(), hosted, FLOOR_ASIDE),
        };
        beside.count() + kept < limit && holder.fits_beside(held)
    }
}

/// How many free places `holder` can't have, because they are another organization's
/// own: `floor` for each of `organizations`, less what it uses. `others` hold places of
/// the same kind.
fn kept_from<'a>(
    holder: &Holder,
    others: impl Iterator<Item = &'a Holder>,
    organizations: usize,
    floor: usize,
) -> usize {
    let mut used = BTreeMap::from([(holder.organization.as_str(), 0)]);
    for other in others {
        *used.entry(other.organization.as_str()).or_default() += 1;
    }
    // Nothing is kept from an organization that takes what is its own.
    if used[holder.organization.as_str()] < floor {
        return 0;
    }
    let absent = organizations.saturating_sub(used.len());
    let unused = used
        .iter()
        .filter(|(organization, _)| **organization != holder.organization)
        .map(|(_, used)| floor.saturating_sub(*used));
    absent * floor + unused.sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Take places for `callers` in turn, and say who got one.
    fn taken(budget: Budget, callers: impl IntoIterator<Item = Holder>) -> (Vec<Holder>, usize) {
        hosting(1, budget, callers)
    }

    fn hosting(
        hosted: usize,
        budget: Budget,
        callers: impl IntoIterator<Item = Holder>,
    ) -> (Vec<Holder>, usize) {
        let mut held = Vec::new();
        let mut refused = 0;
        for caller in callers {
            if budget.has_room(&caller, held.iter(), hosted) {
                held.push(caller);
            } else {
                refused += 1;
            }
        }
        (held, refused)
    }

    fn member(device: usize) -> Holder {
        Holder::team(TeamPlace::Member, "org-1", &format!("mdev-{device}"))
    }

    #[test]
    fn one_device_takes_its_share_and_leaves_the_rest_of_the_organizations() {
        let (held, refused) = taken(TEAM, (0..20).map(|_| member(1)));
        assert_eq!((held.len(), refused), (8, 12));
        assert!(TEAM.has_room(&member(2), held.iter(), 1));
        // A device's id is its organization's own.
        let elsewhere = Holder::team(TeamPlace::Member, "org-2", "mdev-1");
        assert!(TEAM.has_room(&elsewhere, held.iter(), 2));
    }

    fn aside(place: TeamPlace, organization: usize, id: usize) -> Holder {
        let organization = format!("org-{organization}");
        Holder::team(place, &organization, &format!("id-{id}"))
    }

    /// Each class, and what one caller of it and one organization may have.
    const ASIDE: [(TeamPlace, usize); 3] = [
        (TeamPlace::Join, 2),
        (TeamPlace::Waiting, 4),
        (TeamPlace::Removed, 2),
    ];

    #[test]
    fn each_class_beside_the_members_has_one_place_a_caller_and_a_few_together() {
        for (place, together) in ASIDE {
            let same = [aside(place, 1, 1), aside(place, 1, 1)];
            assert_eq!(taken(TEAM, same).0.len(), 1, "{place:?}");
            let others = (0..10).map(|id| aside(place, 1, id));
            assert_eq!(taken(TEAM, others).0.len(), together, "{place:?}");
        }
        // One organization can fill them all, and they fit.
        let full = ASIDE.map(|(place, together)| (0..together).map(move |id| aside(place, 1, id)));
        let (held, refused) = taken(TEAM, full.into_iter().flatten());
        assert_eq!((held.len(), refused), (TEAM.aside, 0));
    }

    /// More of each class than there are places for.
    fn everyone_aside(organization: usize) -> impl Iterator<Item = Holder> {
        ASIDE
            .into_iter()
            .flat_map(move |(place, _)| (0..10).map(move |id| aside(place, organization, id)))
    }

    /// Being told to come back costs nothing, so whoever holds one organization's link
    /// can dial again and again. The others' joins still get in.
    #[test]
    fn nobody_keeps_everyone_from_joining_another_organization() {
        let (held, _) = hosting(2, TEAM, everyone_aside(0));
        assert_eq!(held.len(), TEAM.aside - 2);
        let joins = (0..2).map(|invite| aside(TeamPlace::Join, 1, invite));
        let (held, refused) = hosting(2, TEAM, held.into_iter().chain(joins));
        assert_eq!((held.len(), refused), (TEAM.aside, 0));

        for (hosted, most) in [(1, 8), (2, 6), (3, 4), (4, 2), (8, 2)] {
            let (held, _) = hosting(hosted, TEAM, everyone_aside(0));
            assert_eq!(held.len(), most, "{hosted} hosted");
        }
        for hosted in 2..=4 {
            let (held, _) = hosting(hosted, TEAM, (1..hosted).flat_map(everyone_aside));
            assert_eq!(held.len(), TEAM.aside - 2, "{hosted} hosted");
            let (all, _) = hosting(hosted, TEAM, held.into_iter().chain(everyone_aside(0)));
            assert_eq!(all.len(), TEAM.aside, "{hosted} hosted");
        }
    }

    /// Whoever holds a link, waits for an owner or was removed keeps no member out,
    /// of their own organization or another, however many of them there are.
    #[test]
    fn nobody_who_stands_aside_takes_a_members_place() {
        let (held, _) = taken(TEAM, (0..20).flat_map(everyone_aside));
        assert_eq!(held.len(), TEAM.aside);
        let (all, refused) = taken(TEAM, held.into_iter().chain((0..28).map(member)));
        assert_eq!((all.len() - TEAM.aside, refused), (28, 0));

        // And the other way around.
        let (members, _) = taken(TEAM, (0..40).map(member));
        assert!(TEAM.has_room(&aside(TeamPlace::Join, 1, 1), members.iter(), 1));
    }

    fn of(organization: usize, devices: usize) -> impl Iterator<Item = Holder> {
        (0..devices).map(move |device| {
            let organization = format!("org-{organization}");
            Holder::team(TeamPlace::Member, &organization, &format!("mdev-{device}"))
        })
    }

    /// Each has four places of its own, whichever of the others came first and
    /// however many they would take, up to as many as there are places for.
    #[test]
    fn every_hosted_organization_has_places_no_other_can_take() {
        // What one organization can have falls by four for each one from the third on.
        for (hosted, most) in [(1, 28), (2, 28), (3, 24), (5, 16), (8, 4)] {
            let (held, _) = hosting(hosted, TEAM, of(0, 40));
            assert_eq!(held.len(), most, "{hosted} hosted");
        }
        // Together they leave the last one its own, and it can take them.
        for hosted in 2..=8 {
            let crowd = (0..hosted - 1).flat_map(|organization| of(organization, 40));
            let (held, _) = hosting(hosted, TEAM, crowd);
            assert_eq!(held.len(), TEAM.main - FLOOR, "{hosted} hosted");
            let (all, _) = hosting(hosted, TEAM, held.into_iter().chain(of(hosted - 1, 40)));
            assert_eq!(all.len(), TEAM.main, "{hosted} hosted");
        }
        // More than that can't each have four. Nothing goes over the link's.
        let (held, _) = hosting(
            20,
            TEAM,
            (0..20).flat_map(|organization| of(organization, 40)),
        );
        assert_eq!(held.len(), TEAM.main);
    }

    /// A place that is kept for an organization is not kept twice.
    #[test]
    fn what_an_organization_uses_of_its_own_places_is_not_kept_again() {
        let (held, _) = hosting(3, TEAM, of(1, 2).chain(of(2, 10)).chain(of(0, 40)));
        let first = held.iter().filter(|held| held.organization == "org-0");
        // Two used by one, ten by another, and two more kept for the first of them.
        assert_eq!(first.count(), TEAM.main - 2 - 10 - 2);
    }

    #[test]
    fn one_phone_may_use_every_place_the_phones_have() {
        let (held, refused) = taken(PHONES, (0..10).map(|_| Holder::phone("device-1")));
        assert_eq!((held.len(), refused), (8, 2));
    }

    // The hub has to run out of places before the relay does: only the hub can
    // tell a member, or a paired phone, from a stranger. Raising what the hub
    // serves past this takes a relay deploy first.
    const _: () = assert!(PHONES.threads() < dure_relay::MAX_CLIENTS_PER_SERVER);
    const _: () = assert!(TEAM.threads() < dure_relay::MAX_CLIENTS_PER_SERVER);
}
