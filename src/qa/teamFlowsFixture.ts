// Development-only stand-in for the app's Rust side of the workspace flows
// (#1434): the keys, the presence prompt, the host and the other person's
// app, all in memory. It answers as the contract says they would, with
// short pauses where a person or a host would take time, so every screen of
// the flows can be reached and captured. Nothing here is a real key, link
// or code.
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamJoin,
	TeamJoinProgress,
	TeamOpenInvite,
	TeamWaitingJoin,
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

function seedSnapshot(seed: TeamFlowsSeed): TeamFlowsSnapshot {
	const empty: TeamFlowsSnapshot = {
		hosting: { available: true, phones: PHONES },
		invites: new Map(),
		waiting: new Map(),
		joins: [],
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
	onWorkspace: (workspace: FakeWorkspace) => void,
) {
	let snapshot = seedSnapshot(seed);
	const listeners = new Set<() => void>();
	const set = (next: TeamFlowsSnapshot) => {
		snapshot = next;
		for (const listener of listeners) listener();
	};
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
				onWorkspace({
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
			onWorkspace({ id: organization, name: draft.name, owner: true });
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
				onWorkspace({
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
