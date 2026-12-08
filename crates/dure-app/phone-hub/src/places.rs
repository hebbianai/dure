//! Who a connection belongs to, and how many each may have at a time.
//!
//! A link serves a fixed number of connections. Whoever has proved nothing yet
//! shares a pool of its own, in which the oldest goes when a new one comes: a
//! stranger who dials and says nothing holds up nobody. Once a caller has proved
//! who it is, its connection counts against what that kind of caller has.
//!
//! Members have places that nobody else can take. Whoever is not a member, or not
//! any more, or not yet, stands aside: in places of their own, few of them, which
//! the organizations of one link share. Members of several organizations share
//! theirs too, and one organization leaves the others a few.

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
            // A watch, and the calls of an app that is being used. One organization
            // can't take all the link has for members.
            Self::Team(TeamPlace::Member) => (8, 28),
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

    pub(super) fn id(&self) -> &str {
        &self.id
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

/// Connections that were let go and whose threads have not ended yet.
const LEAVING: usize = 4;

impl Budget {
    /// How many threads may serve connections, which bounds everything else. A
    /// connection that can't be let go, because the gate is still judging it,
    /// keeps its thread.
    pub(super) const fn threads(self) -> usize {
        self.unproved + self.main + self.aside + LEAVING
    }

    /// Whether `holder` has a place beside those who hold one.
    pub(super) fn has_room<'a>(
        self,
        holder: &Holder,
        held: impl Iterator<Item = &'a Holder> + Clone,
    ) -> bool {
        let aside = holder.class.stands_aside();
        let limit = if aside { self.aside } else { self.main };
        let beside = held
            .clone()
            .filter(|other| other.class.stands_aside() == aside);
        beside.count() < limit && holder.fits_beside(held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Take places for `callers` in turn, and say who got one.
    fn taken(budget: Budget, callers: impl IntoIterator<Item = Holder>) -> (Vec<Holder>, usize) {
        let mut held = Vec::new();
        let mut refused = 0;
        for caller in callers {
            if budget.has_room(&caller, held.iter()) {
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
        assert!(TEAM.has_room(&member(2), held.iter()));
        // A device's id is its organization's own.
        let elsewhere = Holder::team(TeamPlace::Member, "org-2", "mdev-1");
        assert!(TEAM.has_room(&elsewhere, held.iter()));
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

    /// Whoever holds a link, waits for an owner or was removed keeps no member out,
    /// of their own organization or another, however many of them there are.
    #[test]
    fn nobody_who_stands_aside_takes_a_members_place() {
        let crowd = (0..20).flat_map(|organization| {
            ASIDE
                .into_iter()
                .flat_map(move |(place, _)| (0..10).map(move |id| aside(place, organization, id)))
        });
        let (held, _) = taken(TEAM, crowd);
        assert_eq!(held.len(), TEAM.aside);
        let (all, refused) = taken(TEAM, held.into_iter().chain((0..28).map(member)));
        assert_eq!((all.len() - TEAM.aside, refused), (28, 0));

        // And the other way around.
        let (members, _) = taken(TEAM, (0..40).map(member));
        assert!(TEAM.has_room(&aside(TeamPlace::Join, 1, 1), members.iter()));
    }

    #[test]
    fn one_organization_leaves_another_places_for_its_members() {
        let (held, refused) = taken(TEAM, (0..40).map(member));
        assert_eq!((held.len(), refused), (28, 12));
        let others = (0..10)
            .map(|device| Holder::team(TeamPlace::Member, "org-2", &format!("mdev-{device}")));
        let (all, _) = taken(TEAM, held.into_iter().chain(others));
        assert_eq!(all.len(), TEAM.main);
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
