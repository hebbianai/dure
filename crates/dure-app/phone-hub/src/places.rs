//! Who a connection belongs to, and how many each may have at a time.
//!
//! A link serves a fixed number of connections. Whoever has proved nothing yet
//! shares a pool of its own, in which the oldest goes when a new one comes: a
//! stranger who dials and says nothing holds up nobody. Once a caller has proved
//! who it is, its connection counts against what that kind of caller has, so
//! none of them can take what belongs to another.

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
    /// A member's device, also while its join waits for the owner.
    Member,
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
            Self::Phone => (PHONES.proved, PHONES.proved),
            // A watch, and the calls of an app that is being used.
            Self::Team(TeamPlace::Member) => (8, 32),
            Self::Team(TeamPlace::Removed) => (1, 2),
            // One join for an invite and two for an organization (9.2), so whoever
            // holds a link keeps no member out.
            Self::Team(TeamPlace::Join) => (1, 2),
        };
        Share { each, together }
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
    /// Those that have, of all classes together.
    pub(super) proved: usize,
}

/// The phones' listener, and their relay link.
pub(super) const PHONES: Budget = Budget {
    unproved: 8,
    proved: 8,
};

/// The team link. Several organizations share what is proved.
pub(super) const TEAM: Budget = Budget {
    unproved: 12,
    proved: 40,
};

/// Connections that were let go and whose threads have not ended yet.
const LEAVING: usize = 4;

impl Budget {
    /// How many threads may serve connections, which bounds everything else. A
    /// connection that can't be let go, because the gate is still judging it,
    /// keeps its thread.
    pub(super) const fn threads(self) -> usize {
        self.unproved + self.proved + LEAVING
    }

    /// Whether `holder` has a place beside those who hold one.
    pub(super) fn has_room<'a>(
        self,
        holder: &Holder,
        held: impl Iterator<Item = &'a Holder> + Clone,
    ) -> bool {
        held.clone().count() < self.proved && holder.fits_beside(held)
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

    /// Whoever holds a link, or was removed, can't keep a member out.
    #[test]
    fn joins_and_removed_devices_have_places_outside_the_members() {
        for place in [TeamPlace::Join, TeamPlace::Removed] {
            let caller = |id: usize| Holder::team(place, "org-1", &format!("id-{id}"));
            let (held, _) = taken(TEAM, [caller(1), caller(1), caller(2), caller(3)]);
            assert_eq!(held, [caller(1), caller(2)], "{place:?}");
            let (all, refused) = taken(TEAM, held.into_iter().chain((0..32).map(member)));
            assert_eq!((all.len(), refused), (34, 0));

            // And the other way around: members leave theirs alone.
            let (members, _) = taken(TEAM, (0..40).map(member));
            assert_eq!(members.len(), 32);
            assert!(TEAM.has_room(&caller(1), members.iter()));
        }
    }

    #[test]
    fn one_phone_may_use_every_place_the_phones_have() {
        let (held, refused) = taken(PHONES, (0..10).map(|_| Holder::phone("device-1")));
        assert_eq!((held.len(), refused), (8, 2));
    }

    #[test]
    fn organizations_together_stay_within_the_links_budget() {
        let callers = (0..4).flat_map(|organization| {
            (0..32).map(move |device| {
                let organization = format!("org-{organization}");
                Holder::team(TeamPlace::Member, &organization, &format!("mdev-{device}"))
            })
        });
        assert_eq!(taken(TEAM, callers).0.len(), TEAM.proved);
    }

    // The hub has to run out of places before the relay does: only the hub can
    // tell a member from a stranger.
    const _: () = assert!(PHONES.threads() < dure_relay::MAX_CLIENTS_PER_SERVER);
    const _: () = assert!(TEAM.threads() < dure_relay::MAX_CLIENTS_PER_SERVER);
}
