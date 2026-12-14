// Fixture states for the Channels view's restore notice (#1402): a workspace
// whose host was restored from an earlier copy, as each case comes. It lays
// them over another fixture, so it needs nothing of how that one is made.
// Development only.
import type { TeamChannelsSnapshot, TeamPrincipal, TeamRestored } from "@/lib/team/teamModel";

export type TeamRestoreCase = "lost" | "many" | "own" | "notOwner" | "shorter" | "unknown" | "ended";

/** `fixture` with its open workspace's host restored from an earlier copy:
 * it took another history, and these changes it lost are told (`lost`,
 * `many`); it is a shorter copy, given back what it lost while who is in may
 * be out of date (`shorter`); this app can't tell (`unknown`); or it has it
 * all again (`ended`). `viewer` and `people` name who made the changes. */
export function withRestore<
	Fixture extends {
		snapshot: { organizations: TeamChannelsSnapshot["organizations"] };
		start?: { organization?: string };
	},
>(
	fixture: Fixture,
	what: TeamRestoreCase,
	{ viewer, people, owner = false }: { viewer: string; people: readonly TeamPrincipal[]; owner?: boolean },
): Fixture {
	const open = fixture.start?.organization;
	const named = (id: string) => {
		const one = people.find((each) => each.id === id);
		return { principal: id, handle: one?.handle ?? id, ...(one ? { name: one.name } : {}) };
	};
	const lost: TeamRestored["lost"] = [
		{ kind: "removal", person: named("p-theo"), by: named(viewer), action: "remove" },
		{ kind: "admission", person: named("p-ana"), by: named("p-ray"), action: "invite" },
		{ kind: "leave", person: named("p-ray") },
	];
	const more: TeamRestored["lost"] = ["Jo", "Kai", "Lee", "Max", "Noa", "Oli", "Pia", "Rae"].map((name) => ({
		kind: "admission",
		person: { principal: `p-${name.toLowerCase()}`, handle: name.toLowerCase(), name },
		by: named(viewer),
		action: "invite",
	}));
	const restored: TeamRestored | undefined =
		what === "lost"
			? { lost }
			: what === "own"
				? {
						// Another owner's change, and the person's own to sign again.
						lost: [lost[1]],
						own: {
							state: "sign",
							changes: [
								{ kind: "removal", person: named("p-theo") },
								{ kind: "admission", person: { principal: "p-zed", handle: "zed", name: "Zed Park" }, role: "member" },
							],
							cannot: [
								{
									change: { kind: "admission", person: { principal: "p-kim", handle: "kim", name: "Kim" }, role: "member" },
									why: "taken",
								},
							],
						},
					}
				: what === "notOwner"
					? { lost: [], own: { state: "notAnOwner", back: { by: "owner", owner: named("p-ray") } } }
			: what === "many"
				? { lost: [...lost, ...more] }
				: what === "shorter"
					? { lost: [], sending: true }
					: what === "unknown"
						? { lost: [], cannotTell: true }
						: undefined;
	return {
		...fixture,
		snapshot: {
			...fixture.snapshot,
			organizations: fixture.snapshot.organizations.map((organization) =>
				organization.id === open
					? {
							...organization,
							...(restored ? { membershipConflict: true as const, restored } : { restoreEnded: true as const }),
							...(what === "shorter" || what === "unknown" ? { peopleOutOfDate: true as const } : {}),
							...(owner ? { owner: true as const } : {}),
						}
					: organization,
			),
		},
	} as Fixture;
}
