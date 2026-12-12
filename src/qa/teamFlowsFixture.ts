// Development-only stand-in for the app's Rust side of the workspace flows
// (#1434): the keys, the presence prompt, the host and the other person's
// app, all in memory. It answers as the contract says they would, with
// short pauses where a person or a host would take time, so every screen of
// the flows can be reached and captured. Nothing here is a real key, link
// or code.
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamHostedWorkspace,
	TeamJoin,
	TeamJoinProgress,
	TeamMember,
	TeamOpenInvite,
	TeamWaitingJoin,
	TeamWorkspace,
} from "@/lib/team/flows/flowsModel";
import type { OrganizationId } from "@/lib/team/teamModel";

export type TeamFlowsSeed =
	| "owner"
	| "joiner"
	| "start"
	| "unavailable"
	| "many"
	| "test";

export function teamFlowsSeed(value: string | null): TeamFlowsSeed {
	const seeds: readonly TeamFlowsSeed[] = [
		"joiner",
		"start",
		"unavailable",
		"many",
		"test",
	];
	return seeds.find((each) => each === value) ?? "owner";
}

/** A workspace the stand-in made or joined, for the Channels fixture to
 * list. */
export interface FakeWorkspace {
	id: OrganizationId;
	name: string;
	owner: boolean;
}

const HOUR = 60 * 60_000;
/** How long a person or a host takes, in the stand-in. */
const PROMPT_MS = 700;
const HOST_MS = 1200;
const OTHER_APP_MS = 3500;

/** The shape of a link the stand-in reads: the contract's link (5.1), with
 * made-up values. */
function fakeLink(
	organizationName: string,
	inviterName: string,
	organizationId: string,
): string {
	const document = {
		relay: "relay.example:443",
		serverId: "srv-0f3a",
		hostFingerprint: `SHA256:${"Qx7".repeat(14)}`,
		organizationId,
		inviteId: `inv-${Math.random().toString(16).slice(2, 10)}`,
		inviteKey: "9c".repeat(32),
		rootKey: "41".repeat(32),
		expiresAtMs: Date.now() + 24 * HOUR,
		organizationName,
		inviterName,
	};
	const base64 = btoa(
		String.fromCharCode(...new TextEncoder().encode(JSON.stringify(document))),
	);
	return `dure-team:1?i=${base64.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")}`;
}

/** A link to try the join with: Mina's invite to Harbor. */
export const QA_INVITE_LINK = fakeLink("Harbor", "Mina", "o-harbor");

interface FakeLinkDocument {
	organizationId: string;
	organizationName: string;
	inviterName: string;
	expiresAtMs: number;
}

function readFakeLink(
	text: string,
): { problem: string } | { document: FakeLinkDocument } {
	const scheme = /^dure-team:(\d+)\?i=([A-Za-z0-9_-]+)$/.exec(text);
	if (!scheme) return { problem: "link.malformed" };
	if (scheme[1] !== "1") return { problem: "link.newer" };
	try {
		const json = atob(scheme[2].replace(/-/g, "+").replace(/_/g, "/"));
		const bytes = Uint8Array.from(json, (each) => each.charCodeAt(0));
		const document = JSON.parse(
			new TextDecoder().decode(bytes),
		) as FakeLinkDocument;
		return { document };
	} catch {
		return { problem: "link.malformed" };
	}
}

const PHONES = [
	{ id: "phone-1", label: "Mina's iPhone" },
	{ id: "phone-2", label: "iPad" },
];

function waitingJoin(
	principal: string,
	displayName: string,
	handle: string,
	extra: Partial<TeamWaitingJoin> = {},
): TeamWaitingJoin {
	return {
		principal,
		displayName,
		handle,
		role: "member",
		stage: "ready",
		looksLike: [],
		expiresAtMs: Date.now() + 20 * HOUR,
		...extra,
	};
}

function openInvite(
	key: string,
	extra: Partial<TeamOpenInvite> = {},
): TeamOpenInvite {
	return {
		key,
		role: "member",
		conversations: [],
		expiresAtMs: Date.now() + 22 * HOUR,
		...extra,
	};
}

const member = (
	principal: string,
	displayName: string,
	handle: string,
	role: TeamMember["role"] = "member",
	you = false,
): TeamMember => ({ principal, displayName, handle, role, you });

/** The Channels fixture's team, as its verified membership log says. */
const STUDIO: TeamWorkspace = {
	id: "o-studio",
	name: "Studio",
	role: "owner",
	manages: true,
	members: [
		member("p-mina", "Mina Park", "mina", "owner", true),
		member("p-ray", "Ray Kim", "ray"),
		member("p-ana", "Ana Souza", "ana"),
		member("p-theo", "Theo Laurent", "theo", "viewer"),
	],
};

function seedSnapshot(seed: TeamFlowsSeed): TeamFlowsSnapshot {
	const empty: TeamFlowsSnapshot = {
		hosting: { available: true, phones: PHONES },
		invites: new Map(),
		waiting: new Map(),
		joins: [],
		workspaces: [],
		hosted: [],
	};
	// Mina owns Studio, which this computer hosts.
	const owning: Pick<TeamFlowsSnapshot, "workspaces" | "hosted"> = {
		workspaces: [STUDIO],
		hosted: [
			{ id: STUDIO.id, name: STUDIO.name, state: "active", created: true },
		],
	};
	switch (seed) {
		case "start":
			return { ...empty, hosting: { available: true, phones: [] } };
		case "unavailable":
			return {
				...empty,
				hosting: { available: false, reason: "hosting.backend" },
			};
		case "joiner":
			return {
				...empty,
				joins: [
					{
						id: "join-harbor",
						organizationName: "Harbor",
						inviterName: "Mina",
						displayName: "Theo",
						progress: {
							stage: "code",
							code: "195113",
							admitted: false,
							matched: false,
						},
					},
				],
			};
		case "many":
			return {
				...empty,
				// Also a workspace where this build only reads and posts, one
				// this computer hosts that this app did not make, and a frozen
				// one.
				workspaces: [
					{
						...STUDIO,
						members: [
							...STUDIO.members,
							...Array.from({ length: 9 }, (_, index) =>
								member(
									`p-extra-${index}`,
									`Teammate ${index + 1}`,
									`mate${index + 1}`,
								),
							),
						],
					},
					{
						id: "o-labs",
						name: "Partner labs with a long organization name",
						role: "owner",
						manages: false,
						members: [
							member("p-mina", "Mina Park", "mina", "owner", true),
							member("p-lee", "Lee", "lee", "owner"),
						],
					},
				],
				hosted: [
					{ id: "o-studio", name: "Studio", state: "active", created: true },
					{ id: "o-old", name: "Old team", state: "active", created: false },
					{ id: "o-quiet", name: "Quiet room", state: "frozen", created: true },
				],
				hosting: {
					available: true,
					phones: [
						...PHONES,
						{
							id: "phone-3",
							label: "Pixel 9 with a long name someone gave it",
						},
						{ id: "phone-4", label: "Old iPhone" },
					],
				},
				invites: new Map([
					[
						"o-studio",
						Array.from({ length: 6 }, (_, index) =>
							openInvite(`key-${index}`, {
								role: index === 0 ? "owner" : index === 5 ? "viewer" : "member",
								conversations:
									index % 2 === 0 ? ["c-general", "c-design"] : ["c-general"],
								expiresAtMs: Date.now() + (4 + index * 3) * HOUR,
							}),
						),
					],
				]),
				waiting: new Map([
					[
						"o-studio",
						[
							waitingJoin("p-new-1", "Theo", "theo-2", {
								looksLike: [{ name: "Theo", handle: "theo" }],
							}),
							waitingJoin("p-new-2", "Ada Lovelace", "ada", { role: "viewer" }),
							waitingJoin(
								"p-new-3",
								"Grace Hopper with a long display name",
								"grace",
								{ stage: "answered" },
							),
							waitingJoin("p-new-4", "Lin", "lin", {
								role: "owner",
								stage: "answered",
							}),
						],
					],
				]),
			};
		default:
			return {
				...empty,
				...owning,
				invites: new Map([
					[
						"o-studio",
						[
							openInvite("key-1", { conversations: ["c-general", "c-design"] }),
							openInvite("key-2", {
								role: "owner",
								expiresAtMs: Date.now() + 5 * HOUR,
							}),
						],
					],
				]),
				waiting: new Map([
					[
						"o-studio",
						[
							waitingJoin("p-new-1", "Ray", "ray-2", {
								looksLike: [{ name: "Ray", handle: "ray" }],
								...(seed === "test" ? { testCode: "195113" } : {}),
							}),
							waitingJoin("p-new-2", "Theo", "theo", { stage: "answered" }),
						],
					],
				]),
			};
	}
}

/** The flows' stand-in: a snapshot to subscribe to and the actions that
 * change it. `onWorkspace` hears of each workspace it created or joined. */
export function createFakeTeamFlows(
	seed: TeamFlowsSeed,
	channels: {
		/** A workspace this app now holds, for the Channels fixture to list. */
		onWorkspace(workspace: FakeWorkspace): void;
		/** One this app no longer holds. */
		onGone(organization: OrganizationId): void;
	},
) {
	let snapshot = seedSnapshot(seed);
	const listeners = new Set<() => void>();
	const set = (next: TeamFlowsSnapshot) => {
		snapshot = next;
		for (const listener of listeners) listener();
	};
	/** A workspace this app now holds: its own, which this computer hosts,
	 * or one it joined. */
	const arrive = (workspace: FakeWorkspace) => {
		const you = member(
			"p-mina",
			workspace.owner ? "Mina Park" : "Theo",
			"you",
			workspace.owner ? "owner" : "member",
			true,
		);
		set({
			...snapshot,
			workspaces: [
				...snapshot.workspaces,
				{
					id: workspace.id,
					name: workspace.name,
					role: you.role,
					manages: true,
					members: [you],
				},
			],
			hosted: workspace.owner
				? [
						...snapshot.hosted,
						{
							id: workspace.id,
							name: workspace.name,
							state: "active",
							created: true,
						},
					]
				: snapshot.hosted,
		});
		channels.onWorkspace(workspace);
	};
	const gone = (organization: OrganizationId, hostedToo: boolean) => {
		set({
			...snapshot,
			workspaces: snapshot.workspaces.filter(
				(each) => each.id !== organization,
			),
			hosted: hostedToo
				? snapshot.hosted.filter((each) => each.id !== organization)
				: snapshot.hosted,
		});
		channels.onGone(organization);
	};
	const changeHosted = (
		organization: OrganizationId,
		state: TeamHostedWorkspace["state"],
	) =>
		set({
			...snapshot,
			hosted: snapshot.hosted.map((each) =>
				each.id === organization ? { ...each, state } : each,
			),
		});
	const later = (ms: number, step: () => void) => window.setTimeout(step, ms);
	const pause = (ms: number) =>
		new Promise((resolve) => window.setTimeout(resolve, ms));
	const created = new Map<string, OrganizationId>();
	const changeJoin = (id: string, change: (join: TeamJoin) => TeamJoin) =>
		set({
			...snapshot,
			joins: snapshot.joins.map((each) =>
				each.id === id ? change(each) : each,
			),
		});
	const progress = (id: string, next: TeamJoinProgress) =>
		changeJoin(id, (join) => ({ ...join, progress: next }));
	const join = (id: string) => snapshot.joins.find((each) => each.id === id);
	const withList = <T>(
		map: ReadonlyMap<OrganizationId, readonly T[]>,
		organization: OrganizationId,
		change: (list: readonly T[]) => readonly T[],
	) => new Map(map).set(organization, change(map.get(organization) ?? []));
	/** The inviter admits once the joiner said the numbers matched. */
	const admitLater = (id: string) =>
		later(OTHER_APP_MS, () => {
			const now = join(id);
			if (now?.progress.stage !== "code") return;
			if (now.progress.matched) {
				const organization = `o-${id}`;
				arrive({
					id: organization,
					name: now.organizationName,
					owner: false,
				});
				progress(id, { stage: "joined", organization });
			} else progress(id, { ...now.progress, admitted: true });
		});
	// Mina admits the join the joiner seed starts in, before Theo has said
	// the numbers matched.
	if (seed === "joiner") admitLater("join-harbor");
	// The waiting join that is still answering becomes ready, as the
	// joiner's app reveals.
	later(OTHER_APP_MS * 2, () =>
		set({
			...snapshot,
			waiting: new Map(
				[...snapshot.waiting].map(([organization, list]) => [
					organization,
					list.map((each, index) =>
						index === 1 && seed !== "many"
							? { ...each, stage: "ready" as const }
							: each,
					),
				]),
			),
		}),
	);
	const actions: TeamFlowsActions = {
		create: async (draft) => {
			await pause(PROMPT_MS + HOST_MS);
			const known = created.get(draft.clientId);
			if (known) return { taken: true, organization: known };
			const organization = `o-${draft.clientId.slice(0, 8)}`;
			created.set(draft.clientId, organization);
			arrive({ id: organization, name: draft.name, owner: true });
			return { taken: true, organization };
		},
		invite: async (organization, draft) => {
			await pause(PROMPT_MS);
			const expiresAtMs = Date.now() + 24 * HOUR;
			const invite = openInvite(`key-${crypto.randomUUID()}`, {
				...draft,
				expiresAtMs,
			});
			set({
				...snapshot,
				invites: withList(snapshot.invites, organization, (list) => [
					...list,
					invite,
				]),
			});
			return {
				taken: true,
				link: fakeLink("Studio", "Mina", organization),
				expiresAtMs,
			};
		},
		cancelInvite: async (organization, key) => {
			await pause(PROMPT_MS);
			set({
				...snapshot,
				invites: withList(snapshot.invites, organization, (list) =>
					list.filter((each) => each.key !== key),
				),
			});
			return { taken: true };
		},
		admit: async (organization, principal) => {
			await pause(PROMPT_MS);
			set({
				...snapshot,
				waiting: withList(snapshot.waiting, organization, (list) =>
					list.filter((each) => each.principal !== principal),
				),
			});
			// The first person admitted had been invited to a channel the
			// inviter has since left.
			return {
				taken: true,
				leftOut: principal === "p-new-1" ? ["c-release"] : [],
			};
		},
		refuse: async (organization, principal) => {
			await pause(PROMPT_MS);
			set({
				...snapshot,
				waiting: withList(snapshot.waiting, organization, (list) =>
					list.filter((each) => each.principal !== principal),
				),
			});
			return { taken: true };
		},
		readLink: async (text) => {
			const read = readFakeLink(text);
			if ("problem" in read)
				return { taken: false, notice: { reason: read.problem } };
			const { document } = read;
			const held = snapshot.joins.some(
				(each) => each.organizationName === document.organizationName,
			);
			if (held) return { taken: false, notice: { reason: "link.held" } };
			return {
				taken: true,
				invite: {
					organizationName: document.organizationName,
					inviterName: document.inviterName,
					expiresAtMs: document.expiresAtMs,
				},
			};
		},
		join: async (text, displayName) => {
			const read = readFakeLink(text);
			if ("problem" in read)
				return { taken: false, notice: { reason: read.problem } };
			if ((displayName.match(/\p{Nd}/gu) ?? []).length >= 4)
				return { taken: false, notice: { reason: "display_name.digits" } };
			const id = `join-${crypto.randomUUID().slice(0, 8)}`;
			set({
				...snapshot,
				joins: [
					...snapshot.joins,
					{
						id,
						organizationName: read.document.organizationName,
						inviterName: read.document.inviterName,
						displayName,
						progress: { stage: "joining" },
					},
				],
			});
			later(HOST_MS, () => progress(id, { stage: "waiting" }));
			later(HOST_MS + OTHER_APP_MS, () =>
				progress(id, {
					stage: "code",
					code: "195113",
					admitted: false,
					matched: false,
				}),
			);
			return { taken: true, join: id };
		},
		confirmMatch: async (id) => {
			await pause(PROMPT_MS);
			const now = join(id);
			if (now?.progress.stage !== "code")
				return { taken: false, notice: { reason: "unknown_principal" } };
			if (now.progress.admitted) {
				const organization = `o-${id}`;
				arrive({
					id: organization,
					name: now.organizationName,
					owner: false,
				});
				progress(id, { stage: "joined", organization });
			} else {
				progress(id, { ...now.progress, matched: true });
				admitLater(id);
			}
			return { taken: true };
		},
		cancelJoin: async (id) => {
			progress(id, { stage: "ended", reason: "join.cancelled" });
			return { taken: true };
		},
		dismissJoin: (id) =>
			set({
				...snapshot,
				joins: snapshot.joins.filter((each) => each.id !== id),
			}),
		removeMember: async (organization, principal) => {
			await pause(PROMPT_MS);
			set({
				...snapshot,
				workspaces: snapshot.workspaces.map((each) =>
					each.id === organization
						? {
								...each,
								members: each.members.filter(
									(one) => one.principal !== principal,
								),
							}
						: each,
				),
			});
			return { taken: true };
		},
		leave: async (organization) => {
			await pause(PROMPT_MS);
			const workspace = snapshot.workspaces.find(
				(each) => each.id === organization,
			);
			const owners =
				workspace?.members.filter((each) => each.role === "owner") ?? [];
			if (workspace?.role === "owner" && owners.length < 2)
				return { taken: false, notice: { reason: "invalid_entry.last_owner" } };
			gone(organization, false);
			return { taken: true };
		},
		freeze: async (organization) => {
			await pause(HOST_MS / 2);
			changeHosted(organization, "frozen");
			return { taken: true };
		},
		unfreeze: async (organization) => {
			await pause(PROMPT_MS);
			changeHosted(organization, "active");
			return { taken: true };
		},
		deleteHosted: async (organization) => {
			await pause(HOST_MS / 2);
			gone(organization, true);
			return { taken: true };
		},
		// Here only: a hosted workspace stays hosted.
		forget: async (organization) => {
			await pause(PROMPT_MS);
			gone(organization, false);
			return { taken: true };
		},
		readHosting: async () => {},
	};
	return {
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getSnapshot: () => snapshot,
		actions,
	};
}
