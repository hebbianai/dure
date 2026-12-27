// Development-only root for the Channels view (#1394): the real sidebar
// column and main area over an in-memory organization, at
// `?qaTeamChannels=empty|few|many|memory|memory-unbound|owner|host-private|host-direct|host-open|host-members|host-missing|host-restored|host-restored-owner|host-restored-unknown|host-restored-shorter|host-restored-many|host-restored-ended|personal|personal-channel`, with
// `&qaTeamRefuse=<reason>` to have a reset or a take-down refused. main.tsx mounts it under
// import.meta.env.DEV only, so release builds leave it out. Everything a
// person does here changes the fixture the way the host would answer.
import {
	type Dispatch,
	type SetStateAction,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import {
	type ConversationKey,
	conversationKey,
	conversationOf,
	type TeamAnswerValue,
	type TeamAskResponse,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamHeldSecret,
	type TeamListedConversation,
	type TeamMessage,
	type TeamSecretActions,
} from "@/lib/team/teamModel";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { bytesToBase64 } from "@/lib/platform/base64";
import { fixtureText } from "@/qa/teamChannelsTexts";
import { currentLocalAgents } from "@/components/team/usePersonalAgents";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import { useStore } from "@/store";
import {
	newFixtureChannel,
	newFixtureDm,
	type TeamChannelsFixture,
	type TeamChannelsScenario,
	teamChannelsFixture,
	teamHostSeed,
} from "@/qa/teamChannelsFixture";

/** A copy of `map` with `key` set: the snapshot is never changed in place. */
function withEntry<K, V>(map: ReadonlyMap<K, V>, key: K, value: V): ReadonlyMap<K, V> {
	return new Map(map).set(key, value);
}

function withMessages(
	snapshot: TeamChannelsSnapshot,
	conversation: ConversationKey,
	change: (messages: readonly TeamMessage[]) => readonly TeamMessage[],
): TeamChannelsSnapshot {
	const messages = withEntry(
		snapshot.messages,
		conversation,
		change(snapshot.messages.get(conversation) ?? []),
	);
	return { ...snapshot, messages };
}

function changeMessage(
	snapshot: TeamChannelsSnapshot,
	conversation: ConversationKey,
	seq: number,
	change: (message: TeamMessage) => TeamMessage,
) {
	return withMessages(snapshot, conversation, (list) =>
		list.map((each) => (each.seq === seq ? change(each) : each)),
	);
}

function changeListed(
	snapshot: TeamChannelsSnapshot,
	conversation: ConversationKey,
	change: (listed: TeamListedConversation) => TeamListedConversation,
): TeamChannelsSnapshot {
	const conversations = new Map(
		[...snapshot.conversations].map(([org, list]) => [
			org,
			list.map((each) => (each.key === conversation ? change(each) : each)),
		]),
	);
	return { ...snapshot, conversations };
}

/** A small picture drawn in grays, standing in for an uploaded screenshot. */
async function fixtureImage(seed: string): Promise<string> {
	const canvas = new OffscreenCanvas(480, 300);
	const context = canvas.getContext("2d");
	if (!context) throw new Error("no 2d context");
	const dark = seed.includes("dark");
	context.fillStyle = dark ? "#202020" : "#f4f4f4";
	context.fillRect(0, 0, 480, 300);
	context.fillStyle = dark ? "#2c2c2c" : "#e6e6e6";
	context.fillRect(0, 0, 140, 300);
	for (let row = 0; row < 8; row += 1) {
		context.fillStyle = dark ? "#3a3a3a" : "#d4d4d4";
		context.fillRect(16, 24 + row * 30, 90 - (row % 3) * 14, 10);
		context.fillRect(164, 24 + row * 30, 260 - (row % 4) * 30, 10);
	}
	const blob = await canvas.convertToBlob({ type: "image/png" });
	const bytes = new Uint8Array(await blob.arrayBuffer());
	let binary = "";
	for (const byte of bytes) binary += String.fromCharCode(byte);
	return btoa(binary);
}

/** The core's longest message body, in UTF-8 bytes. */
const MAX_BODY_BYTES = 16 * 1024;
const TAKEN = { taken: true } as const;
const tooLong = (body: string) => new TextEncoder().encode(body).length > MAX_BODY_BYTES;
const refused = (reason: string) => ({ taken: false, notice: { reason } }) as const;
/** What the core's `is_unseen` keeps out of every name: characters that are
 * never drawn, that turn the reading direction, or that draw a blank. */
const UNSEEN: readonly (readonly [number, number])[] = [
	[0xad, 0xad],
	[0x34f, 0x34f],
	[0x61c, 0x61c],
	[0x115f, 0x1160],
	[0x17b4, 0x17b5],
	[0x180b, 0x180f],
	[0x200b, 0x200b],
	[0x200e, 0x200f],
	[0x2028, 0x202e],
	[0x2060, 0x206f],
	[0x2800, 0x2800],
	[0x3164, 0x3164],
	[0xfeff, 0xfeff],
	[0xffa0, 0xffa0],
	[0xfff0, 0xfffc],
	[0x1bca0, 0x1bca3],
	[0x1d173, 0x1d17a],
	[0xe0000, 0xe0fff],
];
/** What joins letters, as some scripts and emoji are written: undrawn too,
 * so a name of nothing else is blank (the core's `joins_letters`). */
const JOINS: readonly (readonly [number, number])[] = [
	[0x200c, 0x200d],
	[0xfe00, 0xfe0f],
];
const within = (ranges: typeof UNSEEN, character: string) => {
	const point = character.codePointAt(0) ?? 0;
	return ranges.some(([low, high]) => point >= low && point <= high);
};
const unseen = (name: string) =>
	[...name].some((character) => within(UNSEEN, character)) ||
	name
		.split(/\s+/)
		.every((word) => [...word].every((character) => within(JOINS, character)));

/** The words the host writes for an answer: the labels chosen, one a line,
 * or a `label: value` line for each field, even one left empty. */
function answerWords(response: TeamAskResponse, value: TeamAnswerValue): string {
	if (value.kind === "select" && response.kind === "select")
		return response.options
			.filter((option) => value.optionIds.includes(option.id))
			.map((option) => option.label)
			.join("\n");
	if (value.kind === "fields" && response.kind === "fields")
		return response.fields
			.map((field) => `${field.label}: ${value.values.find((entry) => entry.id === field.id)?.value ?? ""}`.trimEnd())
			.join("\n");
	if (value.kind === "secret" && response.kind === "secret")
		return `${response.label}: ${value.given ? "given, once" : "not given"}`;
	return "";
}

/** This computer's backend as the fixture holds values (#2843): a value
 * given is held for an hour and said given on its card by `settle`, never
 * kept itself. Atlas's card answered given before the page opened is held
 * from the start. */
function fixtureSecrets(settle: (conversation: ConversationKey, seq: number, value: TeamAnswerValue) => void) {
	const held = new Map<string, TeamHeldSecret>();
	const at = (conversation: ConversationKey, seq: number) => `${conversation}:${seq}`;
	const hour = 3_600_000;
	const seeded = new Set<string>();
	const seed = (conversation: ConversationKey) => {
		if (conversationOf(conversation).conversation !== "d-atlas" || seeded.has(String(conversation))) return;
		seeded.add(String(conversation));
		const now = Date.now();
		held.set(at(conversation, 11), { seq: 11, givenAtMs: now - 2 * 60_000, untilMs: now + hour - 2 * 60_000, state: "held" });
	};
	return {
		release: "once",
		give: async (conversation, seq) => {
			seed(conversation);
			if (held.has(at(conversation, seq))) return { taken: false, notice: { reason: "given_already" } };
			const now = Date.now();
			held.set(at(conversation, seq), { seq, givenAtMs: now, untilMs: now + hour, state: "held" });
			settle(conversation, seq, { kind: "secret", given: true });
			return TAKEN;
		},
		takeBack: async (conversation, seq) => {
			seed(conversation);
			const card = held.get(at(conversation, seq));
			if (card?.state !== "held") return { taken: false, notice: { reason: "not_held" } };
			held.set(at(conversation, seq), { ...card, state: "taken_back", endedAtMs: Date.now() });
			return TAKEN;
		},
		held: async (conversation) => {
			seed(conversation);
			return [...held.entries()].filter(([key]) => key.startsWith(`${conversation}:`)).map(([, card]) => card);
		},
	} satisfies TeamSecretActions;
}

/** The fixture as the host would answer: it takes what the core would take,
 * and refuses with the core's reasons what it would refuse (a body over
 * 16 KB, a channel name already used). It never touches the view's state. */
/** A message as the host leaves it once it is deleted or taken down. */
function goneNow(message: TeamMessage): TeamMessage {
	return { ...message, body: "", attachments: [], reactions: [], deletedAtMs: Date.now() };
}

export function fixtureActions(
	latest: () => TeamChannelsSnapshot,
	update: Dispatch<SetStateAction<TeamChannelsSnapshot>>,
): TeamChannelsActions {
	const images = new Map<string, Promise<string>>();
	const changeOne = (
		conversation: ConversationKey,
		seq: number,
		change: (message: TeamMessage) => TeamMessage,
	) => {
		update((snapshot) => changeMessage(snapshot, conversation, seq, change));
		return TAKEN;
	};
	// As the host does: the person's message carries what was chosen, in
	// words the host writes from it, and settles the question. A value's
	// card is said given by the backend that holds it.
	const settleAsk = (conversation: ConversationKey, seq: number, value: TeamAnswerValue) =>
		update((snapshot) => {
			const messages = snapshot.messages.get(conversation) ?? [];
			const asked = messages.find((each) => each.seq === seq)?.ask;
			if (asked?.state !== "open" || !asked.response) return snapshot;
			const next = messages.reduce((max, each) => Math.max(max, each.seq), 0) + 1;
			const atMs = Date.now();
			const answer: TeamMessage = {
				id: `${conversation}:${next}`,
				conversation: conversationOf(conversation).conversation,
				seq: next,
				author: snapshot.viewer,
				body: answerWords(asked.response, value),
				mentions: [],
				clientId: crypto.randomUUID(),
				createdAtMs: atMs,
				replies: 0,
				answers: { seq, value },
			};
			const settled = { ...asked, state: "answered" as const, settledBy: next, settledAtMs: atMs };
			return withMessages(snapshot, conversation, (list) => [
				...list.map((each) => (each.seq === seq ? { ...each, ask: settled } : each)),
				answer,
			]);
		});
	return {
		show: () => {},
		post: async (conversation, draft, threadRoot) => {
			if (tooLong(draft.body)) return refused("invalid_body.too_long");
			// The bound of changes kept unsent, for the capture of what it says.
			if (new URLSearchParams(window.location.search).get("qaTeamRefuse") === "too_many_unsent")
				return { taken: false, notice: { reason: "too_many_unsent", count: 256 } };
			const agents = draft.mentions.filter((id) => latest().directory.get(id)?.kind === "agent");
			// Past two agents in one message, this person's reach is spent.
			const limited = agents.length >= 2;
			const untilMs = Date.now() + 25 * 60_000;
			update((snapshot) => {
				const list = snapshot.messages.get(conversation) ?? [];
				const seq = list.reduce((max, each) => Math.max(max, each.seq), 0) + 1;
				const posted: TeamMessage = {
					id: `${conversation}:${seq}`,
					conversation: conversationOf(conversation).conversation,
					seq,
					author: snapshot.viewer,
					body: draft.body,
					mentions: draft.mentions,
					clientId: crypto.randomUUID(),
					createdAtMs: Date.now(),
					replies: 0,
					...(threadRoot === undefined ? {} : { threadRoot }),
					...(limited
						? { notDelivered: agents.map((agent) => ({ agent, reason: "member.mentions", untilMs })) }
						: {}),
					...(draft.files.length > 0
						? {
								attachments: draft.files.map((file, index) => ({
									id: `${conversation}:${seq}:${index}`,
									name: file.fileName,
									mediaType: file.mediaType,
									bytes: file.bytes,
									sha256: "0".repeat(64),
								})),
							}
						: {}),
				};
				const next = withMessages(snapshot, conversation, (messages) => [
					...messages.map((each) =>
						each.seq === threadRoot ? { ...each, replies: each.replies + 1 } : each,
					),
					posted,
				]);
				return changeListed(next, conversation, (listed) => ({
					...listed,
					conversation: { ...listed.conversation, lastSeq: seq },
					lastReadSeq: seq,
					unread: 0,
				}));
			});
			return limited ? { taken: true, notice: { reason: "member.mentions", untilMs } } : TAKEN;
		},
		edit: async (conversation, seq, body) =>
			tooLong(body)
				? refused("invalid_body.too_long")
				: changeOne(conversation, seq, (each) => ({ ...each, body, editedAtMs: Date.now() })),
		remove: async (conversation, seq) => changeOne(conversation, seq, goneNow),
		takeDown: async (conversation, seq) => {
			const refused = new URLSearchParams(window.location.search).get("qaTeamRefuse");
			if (refused) return { taken: false, notice: { reason: refused } };
			return changeOne(conversation, seq, goneNow);
		},
		react: async (conversation, seq, emoji, on) => {
			const viewer = latest().viewer;
			return changeOne(conversation, seq, (each) => {
				const reactions = [...(each.reactions ?? [])];
				const index = reactions.findIndex((reaction) => reaction.emoji === emoji);
				const by = new Set(index < 0 ? [] : reactions[index].by);
				if (on) by.add(viewer);
				else by.delete(viewer);
				if (index < 0) reactions.push({ emoji, by: [...by] });
				else if (by.size === 0) reactions.splice(index, 1);
				else reactions[index] = { emoji, by: [...by] };
				return { ...each, reactions };
			});
		},
		answer: async (conversation, seq, value) => {
			settleAsk(conversation, seq, value);
			return TAKEN;
		},
		secrets: fixtureSecrets(settleAsk),
		markRead: async (conversation, seq) => {
			update((snapshot) =>
				changeListed(snapshot, conversation, (listed) => ({
					...listed,
					lastReadSeq: seq,
					unread: 0,
					mentions: 0,
				})),
			);
			return TAKEN;
		},
		readAttachment: async (_conversation, attachment) => {
			const text = fixtureText(attachment.name);
			if (text !== undefined) {
				return { mime: attachment.mediaType, dataB64: bytesToBase64(new TextEncoder().encode(text)) };
			}
			let image = images.get(attachment.id);
			if (!image) {
				image = fixtureImage(attachment.name);
				images.set(attachment.id, image);
			}
			return { mime: attachment.mediaType, dataB64: await image };
		},
		readAttachmentHead: async (_conversation, attachment, _seq, limit) => {
			const text = fixtureText(attachment.name);
			if (text === undefined) throw new Error("team_files_unsupported");
			const all = new TextEncoder().encode(text);
			const bytes = all.slice(0, limit);
			return { bytes, whole: bytes.length === all.length };
		},
		openAttachment: async () => {},
		createChannel: async (organization, channel) => {
			const list = latest().conversations.get(organization) ?? [];
			// The client id names the request: sending it again is the same
			// channel, not a second one.
			const id = `c-${channel.clientId}`;
			const key = conversationKey(organization, id);
			if (list.some((each) => each.key === key)) return { taken: true, conversation: key };
			// As the host refuses a name with what is never drawn, turns the
			// reading direction or draws a blank (the core's check_called),
			// before it looks for one taken.
			if (unseen(channel.name)) return refused("invalid_name.invisible_character");
			if (list.some((each) => each.conversation.name === channel.name)) return refused("name_taken");
			update((snapshot) => ({
				...snapshot,
				conversations: withEntry(snapshot.conversations, organization, [
					...(snapshot.conversations.get(organization) ?? []),
					newFixtureChannel(organization, id, channel.name, channel.visibility),
				]),
				members: withEntry(snapshot.members, key, [snapshot.viewer]),
			}));
			return { taken: true, conversation: key };
		},
		// As the personal workspace's host brings this computer's agents in
		// (#2651): each by the app's name for it, in the channel at once.
		addAgents: async (conversation, agents) => {
			const known = currentLocalAgents();
			update((snapshot) => {
				const directory = new Map(snapshot.directory);
				const principals = agents.map((id) => {
					const app = known.find((each) => each.id === id);
					const principal = `a-local-${id}`;
					directory.set(principal, {
						kind: "agent",
						id: principal,
						name: app?.name ?? id,
						handle: id,
						owner: snapshot.viewer,
						agentId: id,
						...(app ? { provider: app.provider } : {}),
						...(app?.state ? { state: app.state } : {}),
					});
					return principal;
				});
				const members = snapshot.members.get(conversation) ?? [snapshot.viewer];
				return {
					...snapshot,
					directory,
					members: withEntry(snapshot.members, conversation, [...new Set([...members, ...principals])]),
				};
			});
			return TAKEN;
		},
		openDirectMessage: async (organization, principal) => {
			const existing = (latest().conversations.get(organization) ?? []).find(
				(each) =>
					each.conversation.kind === "dm" && each.conversation.parties?.includes(principal),
			);
			if (existing) return { taken: true, conversation: existing.key };
			const id = `d-${organization}-${principal}`;
			const key = conversationKey(organization, id);
			update((snapshot) => ({
				...snapshot,
				conversations: withEntry(snapshot.conversations, organization, [
					...(snapshot.conversations.get(organization) ?? []),
					newFixtureDm(organization, id, snapshot.viewer, principal),
				]),
				members: withEntry(snapshot.members, key, [snapshot.viewer, principal]),
			}));
			return { taken: true, conversation: key };
		},
		// A change kept unsent goes when tried again, as the device client sends it.
		tryAgain: async (conversation, message) => {
			update((snapshot) => ({
				...snapshot,
				unsent: withEntry(
					snapshot.unsent ?? new Map(),
					conversation,
					(snapshot.unsent?.get(conversation) ?? []).filter((each) => each.message !== message),
				),
			}));
			return { taken: true };
		},
		// The fixture lists everyone at once: there is never more to show.
		showMoreMembers: async () => TAKEN,
		// And holds every message.
		showEarlier: async () => ({ taken: true, came: false }),
		tryAllAgain: async () => {
			update((snapshot) => ({ ...snapshot, unsent: new Map() }));
			return { taken: true };
		},
		closeRefused: (conversation, id) =>
			update((snapshot) => ({
				...snapshot,
				refused: withEntry(
					snapshot.refused ?? new Map(),
					conversation,
					(snapshot.refused?.get(conversation) ?? []).filter((each) => each.id !== id),
				),
			})),
		writeAnyway: (conversation) =>
			update((snapshot) => ({
				...snapshot,
				conversations: new Map(
					[...snapshot.conversations].map(([organization, all]) => [
						organization,
						all.map((each) =>
							each.key === conversation ? { ...each, placeNotice: "told" as const } : each,
						),
					]),
				),
			})),
		resetMemory: async (organization) => {
			const refused = new URLSearchParams(window.location.search).get("qaTeamRefuse");
			if (refused) return { taken: false, notice: { reason: refused } };
			update((snapshot) => ({
				...snapshot,
				organizations: snapshot.organizations.map((each) =>
					each.id === organization ? { ...each, memoryBroken: undefined } : each,
				),
			}));
			return { taken: true };
		},
		// The person's own changes go back to the host: nothing of theirs is
		// told any more.
		signAgain: async (organization) => {
			const refused = new URLSearchParams(window.location.search).get("qaTeamRefuse");
			if (refused) return { taken: false, notice: { reason: refused } };
			let signed = 0;
			update((snapshot) => ({
				...snapshot,
				organizations: snapshot.organizations.map((each) => {
					if (each.id !== organization || each.restored?.own?.state !== "sign") return each;
					signed = each.restored.own.changes.length;
					const { own: _signed, ...restored } = each.restored;
					return { ...each, restored };
				}),
			}));
			return { taken: true, signed };
		},
	};
}

/** The pane beside the main area, as the app lays out a sidebar tab. */
function ChannelsLayout({ scenario }: { scenario: TeamChannelsScenario }) {
	return (
		<div data-qa-team-channels={scenario} className="flex h-screen min-h-0 bg-sidebar p-2 pl-0">
			<TeamChannelsPane className="w-64 shrink-0 pt-1" />
			<main className="pane-card-surface relative flex min-w-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
				<TeamChannelsMain />
			</main>
		</div>
	);
}

/** The view over the fixture as a fixed source: every designed state,
 * agents' included. */
function FixtureChannels({ scenario, fixture }: { scenario: TeamChannelsScenario; fixture: TeamChannelsFixture }) {
	const [snapshot, setSnapshot] = useState(fixture.snapshot);
	const current = useRef(snapshot);
	current.current = snapshot;
	const actions = useMemo(() => fixtureActions(() => current.current, setSnapshot), []);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	return (
		<TeamChannelsProvider source={source}>
			<ChannelsLayout scenario={scenario} />
		</TeamChannelsProvider>
	);
}

/** The view over the client state, read through the TeamClient port from
 * the fake host: the wired path, before the device client exists. */
function ClientChannels({ fixture }: { fixture: TeamChannelsFixture }) {
	const host = useMemo(() => createFakeTeamHost(teamHostSeed(fixture)), [fixture]);
	return (
		<TeamClientSource client={host.client}>
			<ChannelsLayout scenario="client" />
		</TeamClientSource>
	);
}

export function TeamChannelsQaRoot({ scenario }: { scenario: TeamChannelsScenario }) {
	const fixture = useMemo(() => teamChannelsFixture(scenario), [scenario]);
	useLayoutEffect(() => {
		if (fixture.app) useStore.setState(fixture.app);
	}, [fixture]);
	useLayoutEffect(() => {
		const { start } = fixture;
		if (!start) return;
		const view = useChannelsView.getState();
		if (start.conversation) view.selectConversation(start.conversation);
		else view.selectOrganization(start.organization);
	}, [fixture]);
	return scenario === "client" ? (
		<ClientChannels fixture={fixture} />
	) : (
		<FixtureChannels scenario={scenario} fixture={fixture} />
	);
}
