// Fixture data for the Channels view (#1394): one person's view of a
// personal organization and a team, in three sizes. Development only; the
// shapes are the view's own (`src/lib/team/teamModel.ts`), so the backend's
// team contract can stand in for this file without touching the view.
import type { FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { withRestore } from "@/qa/teamRestoreFixture";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent, AgentActivity, Project } from "@/types";
import {
	type ConversationKey,
	conversationKey,
	type PrincipalId,
	type TeamAgent,
	type TeamAttachment,
	type TeamChannelsSnapshot,
	type TeamListedConversation,
	type TeamMessage,
	type TeamMilestone,
	type TeamMissingMessages,
	type TeamPrincipal,
	type TeamRefusedChange,
	type TeamUnsent,
} from "@/lib/team/teamModel";

/** `client` is `few` read through the client state over the fake host. */
export type TeamChannelsScenario =
	| "empty"
	| "few"
	| "many"
	| "client"
	| "memory"
	| "memory-unbound"
	| "host-private"
	| "host-direct"
	| "host-open"
	| "host-members"
	| "host-missing"
	| "host-private-owner"
	| "host-members-owner"
	| "host-restored"
	| "host-restored-owner"
	| "host-restored-unknown"
	| "host-restored-shorter"
	| "host-restored-many"
	| "host-restored-ended"
	| "host-restored-own"
	| "host-restored-not-owner"
	| "owner"
	| "unsent"
	| "refused"
	| "personal"
	| "personal-channel";

/** This computer's agents and projects as the app holds them, which the
 * personal workspace offers (#2651). */
export interface TeamChannelsApp {
	agents: Agent[];
	projects: Project[];
	agentActivity: Record<string, AgentActivity>;
}

export interface TeamChannelsFixture {
	snapshot: TeamChannelsSnapshot;
	/** What the view opens on. */
	start?: { organization: string; conversation?: ConversationKey };
	app?: TeamChannelsApp;
}

type WrittenListed = Omit<TeamListedConversation, "key">;
/** A fixture as it is written here: by each conversation's id. */
interface Written {
	snapshot: Omit<
		TeamChannelsSnapshot,
		"conversations" | "members" | "moreMembers" | "messages" | "milestones" | "missing" | "unsent" | "refused"
	> & {
		conversations: ReadonlyMap<string, readonly WrittenListed[]>;
		members: ReadonlyMap<string, readonly PrincipalId[]>;
		messages: ReadonlyMap<string, readonly TeamMessage[]>;
		milestones: ReadonlyMap<string, readonly TeamMilestone[]>;
		missing?: ReadonlyMap<string, readonly TeamMissingMessages[]>;
		unsent?: ReadonlyMap<string, readonly TeamUnsent[]>;
		refused?: ReadonlyMap<string, readonly TeamRefusedChange[]>;
	};
	start?: { organization: string; conversation?: string };
	app?: TeamChannelsApp;
}

/** A written fixture with every conversation under its workspace, as the
 * view takes it. */
function byKey({ snapshot, start, app }: Written): TeamChannelsFixture {
	const keys = new Map<string, ConversationKey>();
	for (const [organization, all] of snapshot.conversations) {
		for (const { conversation } of all) {
			// What is written below names a conversation by its id alone.
			if (keys.has(conversation.id)) throw new Error(`two workspaces of this scenario have a "${conversation.id}"`);
			keys.set(conversation.id, conversationKey(organization, conversation.id));
		}
	}
	const keyed = <Value>(entries: ReadonlyMap<string, Value>) =>
		new Map([...entries].flatMap(([id, value]) => {
			const key = keys.get(id);
			return key ? [[key, value] as const] : [];
		}));
	const opened = start?.conversation === undefined ? undefined : keys.get(start.conversation);
	const { missing, unsent, refused, ...rest } = snapshot;
	return {
		snapshot: {
			...rest,
			conversations: new Map(
				[...snapshot.conversations].map(([organization, all]) => [
					organization,
					all.map((each) => ({ ...each, key: conversationKey(organization, each.conversation.id) })),
				]),
			),
			members: keyed(snapshot.members),
			messages: keyed(snapshot.messages),
			milestones: keyed(snapshot.milestones),
			...(missing ? { missing: keyed(missing) } : {}),
			...(unsent ? { unsent: keyed(unsent) } : {}),
			...(refused ? { refused: keyed(refused) } : {}),
		},
		...(start ? { start: { organization: start.organization, ...(opened ? { conversation: opened } : {}) } } : {}),
		...(app ? { app } : {}),
	};
}

const MINUTE = 60_000;

/** What the core grants a member on a conversation. Editing and deleting
 * one's own messages are granted on the message, never listed here. */
const EVERY_ACTION = [
	"conversation.read",
	"message.post",
	"thread.reply",
	"reaction.add",
	"mention.person",
	"mention.agent",
	"file.upload",
	"file.read",
];

/** What the core grants a member on the organization itself. */
const ORGANIZATION_ACTIONS = ["organization.read", "conversation.create", "dm.open"];

const person = (id: string, name: string, handle = id): TeamPrincipal => ({
	kind: "person",
	id,
	name,
	handle,
});

const agent = (
	id: string,
	name: string,
	owner: PrincipalId,
	extra: Partial<TeamAgent> = {},
): TeamPrincipal => ({
	kind: "agent",
	id,
	name,
	handle: name.toLowerCase().replace(/[^a-z0-9]+/g, "-"),
	owner,
	provider: "claude",
	state: "waiting",
	...extra,
});

/** Today at `hour:minute`, local time; `day` counts back from today. */
function at(hour: number, minute: number, day = 0): number {
	const date = new Date();
	date.setDate(date.getDate() - day);
	date.setHours(hour, minute, 0, 0);
	return date.getTime();
}

const VIEWER = "p-mina";

const PEOPLE = [
	person(VIEWER, "Mina Park", "mina"),
	person("p-ray", "Ray Kim", "ray"),
	person("p-ana", "Ana Souza", "ana"),
	person("p-theo", "Theo Laurent", "theo"),
];

const AGENTS = [
	agent("a-atlas", "Atlas", VIEWER, { state: "working" }),
	agent("a-quill", "Quill", VIEWER, { manager: "a-atlas", provider: "codex", state: "working" }),
	agent("a-probe", "Probe", VIEWER, { manager: "a-atlas", state: "needs_owner", mentionableBy: "owner" }),
	agent("a-juno", "Juno", "p-ana", { state: "offline", provider: "gemini" }),
	agent("a-sable", "Sable", "p-ray", { manager: "a-atlas", provider: "codex", mentionableBy: "owner" }),
];

function directoryOf(principals: readonly TeamPrincipal[]): Map<PrincipalId, TeamPrincipal> {
	return new Map(principals.map((each) => [each.id, each]));
}

/** A fixture table, keyed by literal ids, as the snapshot's Map. */
function keyed<V>(entries: Record<string, V>): Map<string, V> {
	return new Map(Object.entries(entries));
}

function listed(
	id: string,
	{
		name,
		dm,
		privateChannel,
		lastSeq = 0,
		unread = 0,
		mentions = 0,
	}: {
		name?: string;
		dm?: readonly [PrincipalId, PrincipalId];
		privateChannel?: boolean;
		lastSeq?: number;
		unread?: number;
		mentions?: number;
	},
): WrittenListed {
	return {
		conversation: {
			id,
			kind: dm ? "dm" : "channel",
			visibility: dm || privateChannel ? "private" : "open",
			...(name ? { name } : {}),
			...(dm ? { parties: dm } : {}),
			lastSeq,
		},
		lastReadSeq: lastSeq - unread,
		unread,
		mentions,
		granted: EVERY_ACTION,
	};
}

let clientIds = 0;

function message(
	conversation: string,
	seq: number,
	author: PrincipalId,
	createdAtMs: number,
	body: string,
	extra: Partial<TeamMessage> = {},
): TeamMessage {
	clientIds += 1;
	return {
		id: `${conversation}:${seq}`,
		conversation,
		seq,
		author,
		body,
		mentions: [],
		clientId: `fixture-${clientIds}`,
		createdAtMs,
		replies: 0,
		...extra,
	};
}

function attachment(id: string, name: string, mediaType: string, bytes: number): TeamAttachment {
	return { id, name, mediaType, bytes, sha256: "0".repeat(64) };
}

function milestone(
	id: string,
	agentId: PrincipalId,
	kind: string,
	atMs: number,
	conversation: string,
	threadRoot?: number,
	fields: Record<string, string> = {},
): TeamMilestone {
	return {
		id,
		agent: agentId,
		kind,
		atMs,
		evidence: kind === "pr.linked" ? "reported" : "observed",
		conversation,
		...(threadRoot === undefined ? {} : { threadRoot }),
		fields,
	};
}

/** The design conversation: every kind of row the view draws. */
function designTimeline(conversation: string): {
	messages: TeamMessage[];
	milestones: TeamMilestone[];
} {
	const c = conversation;
	const messages: TeamMessage[] = [
		message(c, 1, "p-ray", at(17, 40, 1), "Pushed the new sidebar tokens. Light and dark are tuned separately, as the charter asks.", {
			attachments: [
				attachment("img-light", "sidebar-light.png", "image/png", 184_320),
				attachment("img-dark", "sidebar-dark.png", "image/png", 179_002),
				attachment("tokens", "tokens.json", "application/json", 4_301),
			],
			reactions: [
				{ emoji: "👍", by: [VIEWER, "p-ana"] },
				{ emoji: "👀", by: ["p-theo"] },
			],
		}),
		message(c, 2, "p-ana", at(17, 52, 1), "Spacing between groups is **12px** now, down from 16. Rows keep their 28px height.", {
			editedAtMs: at(17, 55, 1),
		}),
		message(c, 3, "p-ray", at(9, 12), "", { deletedAtMs: at(9, 13) }),
		message(c, 4, "p-ray", at(9, 20), "@atlas can you check the CSP draft against section 12? Links have to open outside the app, and inline images are PNG, JPEG, GIF or WebP only.", {
			mentions: ["a-atlas"],
			replies: 4,
		}),
		message(c, 5, "a-atlas", at(9, 22), "On it. I'll read the draft and the vectors first, then report here.", {
			threadRoot: 4,
			onBehalfOf: ["p-ray"],
		}),
		message(c, 6, "a-quill", at(9, 31), "Checked every `img-src` and `connect-src` entry. Two things:\n\n- `data:` is allowed for images, which the chat thumbnails need\n- nothing allows `unsafe-inline` for scripts", {
			threadRoot: 4,
			onBehalfOf: ["p-ray"],
		}),
		message(c, 7, "p-ray", at(9, 40), "Thanks, that matches what I expected.", { threadRoot: 4 }),
		message(c, 8, "a-atlas", at(9, 44), "Opened a pull request with the policy and a test that loads a hostile message. See https://github.com/example/dure/pull/1402", {
			threadRoot: 4,
			onBehalfOf: ["p-ray"],
		}),
		message(c, 9, "p-theo", at(10, 5), "Rules for message text, for anyone writing fixtures:\n\n```md\n**bold**, _emphasis_, `code`, [links](https://example.com)\n```\n\n> Raw HTML never renders, it shows as text.", {}),
		message(c, 10, "p-ray", at(10, 18), "@quill and @juno, could you both review the copy for the empty states?", {
			mentions: ["a-quill", "a-juno"],
			notDelivered: [
				{ agent: "a-quill", reason: "agent.incoming", untilMs: at(11, 0) },
				{ agent: "a-juno", reason: "delivery.expired" },
			],
		}),
		message(c, 11, "a-atlas", at(10, 31), "Which nonce strategy should the CSP use for the one inline style left in the splash screen?", {
			question: {
				response: {
					kind: "select",
					options: [
						{ id: "nonce", label: "A nonce per load" },
						{ id: "hash", label: "A hash of the style" },
						{ id: "move", label: "Move it to a stylesheet" },
					],
					minSelections: 1,
					maxSelections: 1,
				},
				answerers: [VIEWER],
			},
		}),
		message(c, 12, "a-juno", at(10, 40), "Which locales should the empty-state copy go to first?", {
			question: {
				response: {
					kind: "select",
					options: [
						{ id: "all", label: "All seven" },
						{ id: "en", label: "English, then the rest" },
					],
					minSelections: 1,
					maxSelections: 1,
				},
				answerers: ["p-ana"],
			},
		}),
		message(c, 13, "a-sable", at(10, 52), "@probe please run the layout smoke on the new tokens.", {
			mentions: ["a-probe"],
			notDelivered: [{ agent: "a-probe", reason: "conversation.agent_run" }],
		}),
		message(c, 14, "p-ana", at(11, 3), "@mina the captures look right to me. Anything else before review?", {
			mentions: [VIEWER],
			reactions: [{ emoji: "✅", by: ["p-ray"] }],
		}),
	];
	const milestones = [
		milestone("m1", "a-atlas", "agent.started", at(9, 21), c, 4),
		milestone("m2", "a-quill", "agent.started", at(9, 25), c, 4),
		milestone("m3", "a-quill", "agent.turn_finished", at(9, 31), c, 4),
		milestone("m4", "a-atlas", "pr.linked", at(9, 44), c, 4, { url: "https://github.com/example/dure/pull/1402" }),
		milestone("m5", "a-atlas", "agent.turn_finished", at(9, 45), c, 4),
		milestone("m6", "a-juno", "agent.failed", at(10, 42), c, undefined, { failure: "usage_limit" }),
		milestone("m7", "a-probe", "approval.needed", at(10, 55), c),
	];
	return { messages, milestones };
}

function fewFixture(): Written {
	const design = designTimeline("c-design");
	const general = [
		message("c-general", 1, "p-theo", at(8, 2), "Morning. Release notes for 0.3 are in the doc."),
		message("c-general", 2, "p-ana", at(8, 30), "Thanks, reading now."),
		// An owner took one down: the host's word, nothing of it shown.
		message("c-general", 3, "p-theo", at(9, 5), "", { deletedAtMs: at(9, 40), shownAs: "removed" }),
		message("c-general", 4, "p-ray", at(11, 10), "Lunch at noon?"),
	];
	const dmRay = [
		message("d-ray", 1, "p-ray", at(11, 20), "Do you have a minute for the CSP review after lunch?"),
	];
	const dmAtlas = [
		message("d-atlas", 1, VIEWER, at(8, 50), "Keep an eye on #design today, Ray may ask you for the CSP check."),
		message("d-atlas", 2, "a-atlas", at(8, 51), "Will do."),
	];
	const notes = [
		message("c-notes", 1, VIEWER, at(18, 0, 2), "Ideas for the onboarding flow:\n\n1. Start with one agent\n2. Show the Work view early\n3. Ask before the first push"),
		message("c-notes", 2, "a-atlas", at(18, 4, 2), "Noted. I'll draft the copy for step 2 when you're ready."),
	];
	const members = {
		"c-design": [...PEOPLE.map((p) => p.id), ...AGENTS.map((a) => a.id)],
		"c-general": PEOPLE.map((p) => p.id),
		"c-release": [VIEWER, "p-ray", "a-atlas"],
		"d-ray": [VIEWER, "p-ray"],
		"d-atlas": [VIEWER, "a-atlas"],
		"c-notes": [VIEWER, "a-atlas", "a-quill", "a-probe"],
	};
	return {
		snapshot: {
			viewer: VIEWER,
			organizations: [
				{ id: "o-personal", name: "Mina Park", personal: true, granted: ORGANIZATION_ACTIONS },
				{ id: "o-studio", name: "Studio", personal: false, granted: ORGANIZATION_ACTIONS },
			],
			organizationMembers: keyed({
				"o-personal": [VIEWER, ...AGENTS.filter((each) => each.kind === "agent" && each.owner === VIEWER).map((each) => each.id)],
				"o-studio": [...PEOPLE, ...AGENTS].map((each) => each.id),
			}),
			directory: directoryOf([...PEOPLE, ...AGENTS]),
			conversations: keyed({
				"o-personal": [listed("c-notes", { name: "notes", lastSeq: 2 })],
				"o-studio": [
					listed("c-general", { name: "general", lastSeq: 4, unread: 1 }),
					listed("c-design", { name: "design", lastSeq: 14, unread: 4, mentions: 1 }),
					listed("c-release", { name: "release", privateChannel: true }),
					listed("d-ray", { dm: [VIEWER, "p-ray"], lastSeq: 1, unread: 1, mentions: 1 }),
					listed("d-atlas", { dm: [VIEWER, "a-atlas"], lastSeq: 2 }),
				],
			}),
			members: keyed(members),
			messages: keyed({
				"c-design": design.messages,
				"c-general": general,
				"d-ray": dmRay,
				"d-atlas": dmAtlas,
				"c-notes": notes,
			}),
			milestones: keyed({ "c-design": design.milestones }),
		},
		start: { organization: "o-studio", conversation: "c-design" },
	};
}

const CHANNEL_WORDS = [
	"general", "design", "release", "desktop", "mobile", "backend", "hub",
	"onboarding", "docs", "support", "security", "infra", "billing", "growth",
	"research", "qa", "incidents", "random", "hiring", "marketing", "sales",
	"partners", "legal", "finance", "ops", "data", "ml", "search", "perf",
	"accessibility",
];

const LINES = [
	"Merged the fix for the sidebar scroll memory.",
	"Can someone look at the flaky test in the hub suite? It fails one run in twenty.",
	"The release build is green on all three platforms.",
	"I moved the copy review to Thursday so the translations can land first.",
	"Numbers from the load test: page reads stay under 20 ms at 100k messages.",
	"Agreed. Let's keep the default and revisit after the beta.",
	"Here's the summary from the design review:\n\n- quieter mention counts\n- no avatars column\n- threads open beside the conversation",
	"Pushed a draft. It's rough, but the structure is there.",
	"I'll take the Korean strings.",
	"Small thing: the empty state should offer the next action, not just say it's empty.",
];

function manyFixture(): Written {
	const people = [
		...PEOPLE,
		...Array.from({ length: 16 }, (_, index) =>
			person(`p-${index}`, `Member ${String.fromCharCode(65 + index)}. ${["Lee", "Okafor", "Rossi", "Tanaka", "Silva", "Novak", "Haddad", "Moreau"][index % 8]}`),
		),
	];
	const agents: TeamPrincipal[] = [...AGENTS];
	for (let index = 0; index < 20; index += 1) {
		const owner = people[index % 6].id;
		const manager = index > 3 && index % 3 !== 0 ? `a-many-${index - 3}` : undefined;
		agents.push(
			agent(`a-many-${index}`, `Worker ${index + 1}`, owner, {
				...(manager ? { manager } : {}),
				provider: (["claude", "codex", "gemini"] as const)[index % 3],
				state: (["working", "waiting", "needs_owner", "offline", "working"] as const)[index % 5],
			}),
		);
	}
	const directory = directoryOf([...people, ...agents]);
	const design = designTimeline("c-design");
	const authors = [...people.slice(0, 8).map((p) => p.id), "a-atlas", "a-quill", "a-sable"];
	const many: TeamMessage[] = [];
	let seq = 0;
	for (let index = 0; index < 150; index += 1) {
		seq += 1;
		const day = Math.max(0, 3 - Math.floor(index / 40));
		const minute = (index % 40) * 9;
		many.push(
			message("c-design", seq, authors[(index * 7) % authors.length], at(9 + Math.floor(minute / 60), minute % 60, day), LINES[index % LINES.length], {
				...(index % 11 === 0 ? { reactions: [{ emoji: "👍", by: authors.slice(0, 1 + (index % 5)) }] } : {}),
			}),
		);
	}
	// The design conversation's own rows follow, renumbered after the history.
	const offset = seq;
	const designRows = design.messages.map((each) => ({
		...each,
		id: `c-design:${each.seq + offset}`,
		seq: each.seq + offset,
		...(each.threadRoot === undefined ? {} : { threadRoot: each.threadRoot + offset }),
	}));
	const threadRoot = 4 + offset;
	const longThread = Array.from({ length: 36 }, (_, index) =>
		message("c-design", designRows.length + offset + index + 1, authors[index % authors.length], at(9, 50) + index * MINUTE, LINES[(index + 3) % LINES.length], {
			threadRoot,
		}),
	);
	const root = designRows.find((each) => each.seq === threadRoot);
	if (root) root.replies += longThread.length;
	const designMessages = [...many, ...designRows, ...longThread];
	const milestones = design.milestones.map((each) => ({
		...each,
		...(each.threadRoot === undefined ? {} : { threadRoot: each.threadRoot + offset }),
	}));

	const channels = CHANNEL_WORDS.map((word, index) =>
		listed(`c-${word}`, {
			name:
				index === 5
					? "release-train-q4-planning-retros-and-follow-ups"
					: word === "design"
						? "design"
						: word,
			privateChannel: index % 7 === 3,
			lastSeq: word === "design" ? designMessages.length : 20 + index,
			unread: word === "design" ? 130 : index % 3 === 0 ? 5 + index : 0,
			mentions: word === "design" ? 120 : index % 5 === 0 ? index % 9 : 0,
		}),
	).filter((each, index, list) => list.findIndex((other) => other.conversation.id === each.conversation.id) === index);
	const dms = people.slice(1, 13).map((each, index) =>
		listed(`d-${each.id}`, {
			dm: [VIEWER, each.id],
			lastSeq: 5,
			unread: index % 4 === 0 ? 2 : 0,
			mentions: index % 4 === 0 ? 2 : 0,
		}),
	);
	const agentDms = ["a-atlas", "a-quill"].map((id) => listed(`d-${id}`, { dm: [VIEWER, id], lastSeq: 3 }));
	return {
		snapshot: {
			viewer: VIEWER,
			organizations: [
				{ id: "o-personal", name: "Mina Park", personal: true, granted: ORGANIZATION_ACTIONS },
				{ id: "o-studio", name: "Studio", personal: false, granted: ORGANIZATION_ACTIONS },
				{ id: "o-labs", name: "Partner labs with a long organization name", personal: false, granted: ORGANIZATION_ACTIONS },
			],
			organizationMembers: keyed({
				"o-personal": [VIEWER, "a-atlas", "a-quill", "a-probe"],
				"o-studio": [...directory.keys()],
				"o-labs": [VIEWER, "p-ray"],
			}),
			directory,
			conversations: keyed({
				"o-personal": [listed("c-notes", { name: "notes", lastSeq: 0 })],
				"o-studio": [...channels, ...dms, ...agentDms],
				"o-labs": [listed("c-labs", { name: "shared", lastSeq: 9, unread: 9, mentions: 3 })],
			}),
			members: keyed({ "c-design": [...directory.keys()] }),
			messages: keyed({ "c-design": designMessages }),
			milestones: keyed({ "c-design": milestones }),
		},
		start: { organization: "o-studio", conversation: "c-design" },
	};
}

function emptyFixture(): Written {
	return {
		snapshot: {
			viewer: VIEWER,
			organizations: [
				{ id: "o-personal", name: "Mina Park", personal: true, granted: ORGANIZATION_ACTIONS },
				{ id: "o-studio", name: "Studio", personal: false, granted: ORGANIZATION_ACTIONS },
			],
			organizationMembers: keyed({
				"o-personal": [VIEWER, "a-atlas"],
				"o-studio": [VIEWER, "p-ray", "a-atlas"],
			}),
			directory: directoryOf([PEOPLE[0], PEOPLE[1], AGENTS[0]]),
			conversations: keyed({
				"o-personal": [],
				"o-studio": [listed("c-ideas", { name: "ideas" })],
			}),
			members: keyed({ "c-ideas": [VIEWER, "p-ray", "a-atlas"] }),
			messages: keyed({}),
			milestones: keyed({}),
		},
	};
}

/** A channel just created, as the host would list it to its creator. */
export function newFixtureChannel(
	organization: string,
	id: string,
	name: string,
	visibility: "open" | "private",
): TeamListedConversation {
	return {
		key: conversationKey(organization, id),
		...listed(id, { name, privateChannel: visibility === "private" }),
	};
}

/** A direct conversation just opened between the viewer and `other`. */
export function newFixtureDm(
	organization: string,
	id: string,
	viewer: PrincipalId,
	other: PrincipalId,
): TeamListedConversation {
	return { key: conversationKey(organization, id), ...listed(id, { dm: [viewer, other] }) };
}

/** The scenario a `?qaTeamChannels=` value names; "few" when it names none. */
export function teamChannelsScenario(value: string | null): TeamChannelsScenario {
	return value === "empty" ||
		value === "many" ||
		value === "client" ||
		value === "memory" ||
		value === "memory-unbound" ||
		value === "host-private" ||
		value === "host-direct" ||
		value === "host-open" ||
		value === "host-members" ||
		value === "host-missing" ||
		value === "host-private-owner" ||
		value === "host-members-owner" ||
		value === "host-restored" ||
		value === "host-restored-owner" ||
		value === "host-restored-unknown" ||
		value === "host-restored-shorter" ||
		value === "host-restored-many" ||
		value === "host-restored-ended" ||
		value === "host-restored-own" ||
		value === "host-restored-not-owner" ||
		value === "owner" ||
		value === "unsent" ||
		value === "refused" ||
		value === "personal" ||
		value === "personal-channel"
		? value
		: "few";
}

/** "few", where the reader is an owner: the organization's management is
 * theirs, and the host grants them moderation in its channels. */
function ownerFixture(): Written {
	const fixture = fewFixture();
	const open = fixture.start?.organization;
	const { snapshot } = fixture;
	return {
		...fixture,
		snapshot: {
			...snapshot,
			organizations: snapshot.organizations.map((organization) =>
				organization.id === open
					? {
							...organization,
							// As a real host grants an owner: the organization's moderation, in
							// the channels they are a member of.
							granted: [...organization.granted, "organization.manage", "conversation.moderate"],
						}
					: organization,
			),
		},
	};
}

/** "few", with this app's record of what it checked in the organization it
 * opens on no longer holding: on a device that asks the system to confirm
 * a reset (`prompt`), or one that cannot. */
function memoryFixture(prompt: boolean): Written {
	const fixture = fewFixture();
	const open = fixture.start?.organization;
	return {
		...fixture,
		snapshot: {
			...fixture.snapshot,
			organizations: fixture.snapshot.organizations.map((organization) =>
				organization.id === open ? { ...organization, memoryBroken: { prompt } } : organization,
			),
		},
	};
}

/** "few", where the host shows something else than this app followed: the
 * conversation it opens on (a private channel, a direct conversation or an
 * open channel) as another place, the members and some conversations, or
 * messages that could not be checked. */
function otherwiseFixture(
	what: "private" | "direct" | "open" | "members" | "missing",
	owner = false,
): Written {
	const fixture = fewFixture();
	const { snapshot, start } = fixture;
	const organization = start?.organization ?? "";
	const all = snapshot.conversations.get(organization) ?? [];
	const open = all.find(({ conversation }) =>
		what === "direct"
			? conversation.kind === "dm" && (snapshot.messages.get(conversation.id)?.length ?? 0) > 0
			: conversation.id === start?.conversation,
	)?.conversation.id;
	const notice = what === "open" ? "told" : "closed";
	const held = open ? (snapshot.messages.get(open) ?? []) : [];
	return {
		start: { ...start, organization, ...(open ? { conversation: open } : {}) },
		snapshot: {
			...snapshot,
			organizations: snapshot.organizations.map((each) =>
				each.id === organization
					? {
							...each,
							...(owner ? { owner: true as const } : {}),
							...(what === "members" ? { membershipConflict: true as const, leftOut: true as const } : {}),
						}
					: each,
			),
			...(what === "missing" && open
				? {
						messages: new Map(snapshot.messages).set(open, held.slice(0, -1)),
						missing: new Map([[open, [{ seq: held[held.length - 1]?.seq ?? 1 }]]]),
					}
				: {}),
			conversations: new Map(snapshot.conversations).set(
				organization,
				all.map((each) =>
					each.conversation.id === open && what !== "members" && what !== "missing"
						? {
								...each,
								conversation:
									what === "private" ? { ...each.conversation, visibility: "private" as const } : each.conversation,
								placeNotice: notice,
							}
						: each,
				),
			),
		},
	};
}

/** "few", where the host did not answer the person's last changes: an edit
 * of their own message, and a new post, each kept to send again. */
function unsentFixture(): Written {
	const fixture = fewFixture();
	const open = fixture.start?.conversation;
	if (!open) return fixture;
	const held = fixture.snapshot.messages.get(open) ?? [];
	const seq = Math.max(0, ...held.map((each) => each.seq)) + 1;
	const own = message(open, seq, VIEWER, at(11, 10), "Looks good to me, merging after lunch.");
	return {
		...fixture,
		snapshot: {
			...fixture.snapshot,
			messages: new Map(fixture.snapshot.messages).set(open, [...held, own]),
			unsent: new Map([
				[
					open,
					[
						{ change: "edit", message: own.clientId, body: "Looks good to me, merging after the review." },
						{ change: "post", message: "fixture-unsent-post", body: "Can someone check the Windows build before I merge?" },
					],
				],
			]),
		},
	};
}

/** "unsent", where the host is back and refused some of what was kept: an
 * edit of the reader's own message and a long post. Another post waits. */
function refusedFixture(): Written {
	const fixture = unsentFixture();
	const open = fixture.start?.conversation;
	const [edit] = (open && fixture.snapshot.unsent?.get(open)) || [];
	if (!open || !edit) return fixture;
	const log = Array.from(
		{ length: 12 },
		(_, at) => `[${String(at + 1).padStart(2, "0")}:14] link.exe: unresolved external symbol in hmux_session_${at}.obj`,
	);
	return {
		...fixture,
		snapshot: {
			...fixture.snapshot,
			unsent: new Map([[open, (fixture.snapshot.unsent?.get(open) ?? []).filter((kept) => kept !== edit)]]),
			refused: new Map([
				[
					open,
					[
						{ ...edit, id: "fixture-refused-1", notice: { reason: "unknown_message" } },
						{
							id: "fixture-refused-2",
							change: "post",
							message: "fixture-refused-post",
							body: `The Windows build fails for me, here is the whole log:\n${log.join("\n")}`,
							notice: { reason: "invalid_body.too_long" },
						},
					],
				],
			]),
		},
	};
}

/** A fixture as the fake host's seed: each organization with its people,
 * and the conversations the viewer is in with their messages. What the
 * contract does not carry at the people-only milestone (milestones,
 * questions, files) is left out. */
export function teamHostSeed(fixture: TeamChannelsFixture): FakeOrganization[] {
	const { snapshot } = fixture;
	return snapshot.organizations.map((organization) => ({
		workspace: {
			id: organization.id,
			name: organization.name,
			personal: organization.personal,
			principal: snapshot.viewer,
		},
		granted: organization.granted,
		people: (snapshot.organizationMembers.get(organization.id) ?? []).flatMap(
			(id) => snapshot.directory.get(id) ?? [],
		),
		conversations: (snapshot.conversations.get(organization.id) ?? []).map((listed) => ({
			conversation: listed.conversation,
			members: [...(snapshot.members.get(listed.key) ?? [snapshot.viewer])],
			messages: (snapshot.messages.get(listed.key) ?? []).map(
				({ question: _question, attachments: _files, ...message }) => message,
			),
			lastReadSeq: listed.lastReadSeq,
			granted: listed.granted,
		})),
	}));
}

export function teamChannelsFixture(scenario: TeamChannelsScenario): TeamChannelsFixture {
	return byKey(written(scenario));
}

function written(scenario: TeamChannelsScenario): Written {
	switch (scenario) {
		case "empty":
			return emptyFixture();
		case "client":
		case "few":
			return fewFixture();
		case "many":
			return manyFixture();
		case "memory":
			return memoryFixture(true);
		case "memory-unbound":
			return memoryFixture(false);
		case "host-private":
			return otherwiseFixture("private");
		case "host-direct":
			return otherwiseFixture("direct");
		case "host-open":
			return otherwiseFixture("open");
		case "host-members":
			return otherwiseFixture("members");
		case "host-missing":
			return otherwiseFixture("missing");
		case "host-private-owner":
			return otherwiseFixture("private", true);
		case "host-members-owner":
			return otherwiseFixture("members", true);
		case "host-restored":
			return withRestore(fewFixture(), "lost", { viewer: VIEWER, people: PEOPLE });
		case "host-restored-owner":
			return withRestore(fewFixture(), "lost", { viewer: VIEWER, people: PEOPLE, owner: true });
		case "host-restored-unknown":
			return withRestore(fewFixture(), "unknown", { viewer: VIEWER, people: PEOPLE });
		case "host-restored-shorter":
			return withRestore(fewFixture(), "shorter", { viewer: VIEWER, people: PEOPLE });
		case "host-restored-many":
			return withRestore(fewFixture(), "many", { viewer: VIEWER, people: PEOPLE, owner: true });
		case "host-restored-own":
			return withRestore(fewFixture(), "own", { viewer: VIEWER, people: PEOPLE, owner: true });
		case "host-restored-not-owner":
			return withRestore(fewFixture(), "notOwner", { viewer: VIEWER, people: PEOPLE });
		case "host-restored-ended":
			return withRestore(fewFixture(), "ended", { viewer: VIEWER, people: PEOPLE });
		case "unsent":
			return unsentFixture();
		case "refused":
			return refusedFixture();
		case "owner":
			return ownerFixture();
		case "personal":
			return personalFixture();
		case "personal-channel":
			return personalChannelFixture();
	}
}

/** The personal workspace with a channel its person made with two of this
 * computer's agents, who have posted there. */
function personalChannelFixture(): Written {
	const first = personalFixture();
	const release = agent("a-local-release", "Release lead", VIEWER, { state: "working", agentId: "ag-release" });
	const docs = agent("a-local-docs", "Docs", VIEWER, { provider: "codex", agentId: "ag-docs" });
	return {
		...first,
		snapshot: {
			...first.snapshot,
			organizationMembers: keyed({ "o-personal": [VIEWER, release.id, docs.id] }),
			directory: directoryOf([PEOPLE[0], release, docs]),
			conversations: keyed({ "o-personal": [listed("c-launch", { name: "launch", lastSeq: 3 })] }),
			members: keyed({ "c-launch": [VIEWER, release.id, docs.id] }),
			messages: keyed({
				"c-launch": [
					message("c-launch", 1, VIEWER, at(9, 2), "@release-lead @docs we ship 0.2.150 today. Post here as you go.", {
						mentions: [release.id, docs.id],
						shownAs: "local",
					}),
					message("c-launch", 2, release.id, at(9, 6), "The build is green. Notarization is waiting on Apple; I'll post when it clears.", {
						shownAs: "agent",
					}),
					message("c-launch", 3, docs.id, at(9, 11), "The release notes are drafted. Two lines need your call before they go out.", {
						shownAs: "agent",
					}),
				],
			}),
		},
		start: { organization: "o-personal", conversation: "c-launch" },
	};
}

/** The person's own workspace before its first channel (#2651), on a
 * computer that runs a few agents, one of them in a server's project. */
function personalFixture(): Written {
	const here: Project = { id: "pr-dure", name: "dure", path: "/Users/mina/dure", kind: "local", isRepo: true };
	const server: Project = { id: "pr-lab", name: "lab", path: "/srv/lab", kind: "ssh", sshHostId: "lab", isRepo: true };
	const agent = (id: string, displayName: string, extra: Partial<Agent> = {}) =>
		agentFixture({ id, name: id, displayName, projectId: here.id, provider: "claude", ...extra });
	return {
		snapshot: {
			viewer: VIEWER,
			organizations: [{ id: "o-personal", name: "Mina Park", personal: true, granted: ORGANIZATION_ACTIONS }],
			organizationMembers: keyed({ "o-personal": [VIEWER] }),
			directory: directoryOf([PEOPLE[0]]),
			conversations: keyed({ "o-personal": [] }),
			members: keyed({}),
			messages: keyed({}),
			milestones: keyed({}),
		},
		app: {
			projects: [here, server],
			agents: [
				agent("ag-release", "Release lead"),
				agent("ag-docs", "Docs", { provider: "codex" }),
				agent("ag-login", "Fix the login redirect", { runParent: { agentId: "ag-release" } }),
				agent("ag-triage", "Triage"),
				agent("ag-lab", "Lab runner", { projectId: server.id }),
			],
			agentActivity: {
				"ag-release": "working",
				"ag-docs": "waiting",
				"ag-login": "working",
				"ag-triage": "exited",
				"ag-lab": "working",
			},
		},
	};
}
