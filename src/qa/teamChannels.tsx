// Development-only root for the Channels view (#1394): the real sidebar
// column and main area over an in-memory organization, at
// `?qaTeamChannels=empty|few|many`. main.tsx mounts it under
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
import type {
	TeamChannelsActions,
	TeamChannelsSnapshot,
	TeamMessage,
} from "@/lib/team/teamModel";
import {
	newFixtureChannel,
	newFixtureDm,
	type TeamChannelsScenario,
	teamChannelsFixture,
} from "@/qa/teamChannelsFixture";

type Messages = TeamChannelsSnapshot["messages"];

function withMessages(
	snapshot: TeamChannelsSnapshot,
	conversation: string,
	change: (messages: readonly TeamMessage[]) => readonly TeamMessage[],
): TeamChannelsSnapshot {
	const messages: Messages = {
		...snapshot.messages,
		[conversation]: change(snapshot.messages[conversation] ?? []),
	};
	return { ...snapshot, messages };
}

function changeMessage(
	snapshot: TeamChannelsSnapshot,
	conversation: string,
	seq: number,
	change: (message: TeamMessage) => TeamMessage,
) {
	return withMessages(snapshot, conversation, (list) =>
		list.map((each) => (each.seq === seq ? change(each) : each)),
	);
}

function changeListed(
	snapshot: TeamChannelsSnapshot,
	conversation: string,
	change: (listed: TeamChannelsSnapshot["conversations"][string][number]) => TeamChannelsSnapshot["conversations"][string][number],
): TeamChannelsSnapshot {
	const conversations = Object.fromEntries(
		Object.entries(snapshot.conversations).map(([org, list]) => [
			org,
			list.map((each) => (each.conversation.id === conversation ? change(each) : each)),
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

function fixtureActions(
	latest: () => TeamChannelsSnapshot,
	update: Dispatch<SetStateAction<TeamChannelsSnapshot>>,
): TeamChannelsActions {
	const images = new Map<string, Promise<string>>();
	let created = 0;
	return {
		post: async (conversation, draft, threadRoot) => {
			const agents = draft.mentions.filter((id) => latest().directory[id]?.kind === "agent");
			// Past two agents in one message, this person's reach is spent.
			const limited = agents.length >= 2;
			const untilMs = Date.now() + 25 * 60_000;
			update((snapshot) => {
				const list = snapshot.messages[conversation] ?? [];
				const seq = list.reduce((max, each) => Math.max(max, each.seq), 0) + 1;
				const posted: TeamMessage = {
					id: `${conversation}:${seq}`,
					conversation,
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
				let next = withMessages(snapshot, conversation, (messages) => [
					...messages.map((each) =>
						each.seq === threadRoot ? { ...each, replies: each.replies + 1 } : each,
					),
					posted,
				]);
				next = changeListed(next, conversation, (listed) => ({
					...listed,
					conversation: { ...listed.conversation, lastSeq: seq },
					lastReadSeq: seq,
					unread: 0,
				}));
				return next;
			});
			return limited ? { reason: "member.mentions", untilMs } : undefined;
		},
		edit: async (conversation, seq, body) =>
			update((snapshot) =>
				changeMessage(snapshot, conversation, seq, (each) => ({
					...each,
					body,
					editedAtMs: Date.now(),
				})),
			),
		remove: async (conversation, seq) =>
			update((snapshot) =>
				changeMessage(snapshot, conversation, seq, (each) => ({
					...each,
					body: "",
					attachments: [],
					reactions: [],
					deletedAtMs: Date.now(),
				})),
			),
		react: async (conversation, seq, emoji, on) =>
			update((snapshot) =>
				changeMessage(snapshot, conversation, seq, (each) => {
					const reactions = [...(each.reactions ?? [])];
					const index = reactions.findIndex((reaction) => reaction.emoji === emoji);
					const by = new Set(index < 0 ? [] : reactions[index].by);
					if (on) by.add(snapshot.viewer);
					else by.delete(snapshot.viewer);
					if (index < 0) reactions.push({ emoji, by: [...by] });
					else if (by.size === 0) reactions.splice(index, 1);
					else reactions[index] = { emoji, by: [...by] };
					return { ...each, reactions };
				}),
			),
		answer: async (conversation, seq, value) =>
			update((snapshot) =>
				changeMessage(snapshot, conversation, seq, (each) =>
					each.question
						? { ...each, question: { ...each.question, answer: { by: snapshot.viewer, value, atMs: Date.now() } } }
						: each,
				),
			),
		markRead: async (conversation, seq) =>
			update((snapshot) =>
				changeListed(snapshot, conversation, (listed) => ({
					...listed,
					lastReadSeq: seq,
					unread: 0,
					mentions: 0,
				})),
			),
		readAttachment: async (_conversation, attachment) => {
			let image = images.get(attachment.id);
			if (!image) {
				image = fixtureImage(attachment.name);
				images.set(attachment.id, image);
			}
			return { mime: attachment.mediaType, dataB64: await image };
		},
		openAttachment: () => {},
		createChannel: async (organization) => {
			created += 1;
			const id = `c-new-${created}`;
			update((snapshot) => ({
				...snapshot,
				conversations: {
					...snapshot.conversations,
					[organization]: [
						...(snapshot.conversations[organization] ?? []),
						newFixtureChannel(id, `new-channel-${created}`),
					],
				},
				members: { ...snapshot.members, [id]: [snapshot.viewer] },
			}));
			return id;
		},
		openDirectMessage: async (organization, principal) => {
			const existing = (latest().conversations[organization] ?? []).find(
				(each) =>
					each.conversation.kind === "dm" && each.conversation.parties?.includes(principal),
			);
			if (existing) return existing.conversation.id;
			const id = `d-${organization}-${principal}`;
			update((snapshot) => {
				const list = snapshot.conversations[organization] ?? [];
				return {
					...snapshot,
					conversations: {
						...snapshot.conversations,
						[organization]: [...list, newFixtureDm(id, snapshot.viewer, principal)],
					},
					members: { ...snapshot.members, [id]: [snapshot.viewer, principal] },
				};
			});
			return id;
		},
	};
}

export function TeamChannelsQaRoot({ scenario }: { scenario: TeamChannelsScenario }) {
	const fixture = useMemo(() => teamChannelsFixture(scenario), [scenario]);
	const [snapshot, setSnapshot] = useState(fixture.snapshot);
	const current = useRef(snapshot);
	current.current = snapshot;
	const actions = useMemo(() => fixtureActions(() => current.current, setSnapshot), []);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	useLayoutEffect(() => {
		const { start } = fixture;
		if (!start) return;
		const view = useChannelsView.getState();
		view.selectOrganization(start.organization);
		if (start.conversation) view.selectConversation(start.organization, start.conversation);
		if (start.panel) view.openPanel(start.panel);
	}, [fixture]);
	return (
		<TeamChannelsProvider source={source}>
			<div data-qa-team-channels={scenario} className="flex h-screen min-h-0 bg-sidebar p-2 pl-0">
				<TeamChannelsPane className="w-64 shrink-0 pt-1" />
				<main className="pane-card-surface relative flex min-w-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
					<TeamChannelsMain />
				</main>
			</div>
		</TeamChannelsProvider>
	);
}
