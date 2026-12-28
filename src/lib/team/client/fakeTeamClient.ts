// An in-memory team host behind the TeamClient port, for tests and the
// development view. It answers in the contract's own documents and hands
// them over in the device client's forms, read by the same readers: every
// message as checked (a person's as signed, an agent's as an agent's), a
// refusal as `team_refused`. It keeps one log per organization for
// watchers, whose place in it never leaves the fake, and refuses with the
// core's reasons what the core would refuse. It is not the core: it holds
// no policy beyond the grants it is seeded with.
import { deleteAfterRead, editedReceipt } from "@/lib/team/deliveryWait";
import {
	keptChange,
	readNews,
	readReplied,
	readShown,
	readTeamError,
	type TeamAnswer,
	type TeamCommand,
	type TeamRefused,
	type TeamUnsentChange,
	type TeamQuery,
	type TeamRange,
	type TeamWatched,
} from "@/lib/team/client/contract";
import type { JoinedWorkspace, TeamClient } from "@/lib/team/client/teamClient";
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamConversation,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";

/** The core's longest message body, in UTF-8 bytes. */
const MAX_BODY_BYTES = 16 * 1024;

interface FakeConversation {
	conversation: TeamConversation;
	members: PrincipalId[];
	/** Top-level messages and replies, by seq. */
	messages: TeamMessage[];
	/** The viewer's read mark. */
	lastReadSeq: number;
	/** What the viewer is granted there. */
	granted: readonly string[];
}

export interface FakeOrganization {
	workspace: JoinedWorkspace;
	/** What the viewer is granted on the organization. */
	granted: readonly string[];
	people: readonly TeamPrincipal[];
	conversations: FakeConversation[];
	/** Changes the person made that this host has not answered yet. */
	unsent?: TeamUnsentChange[];
}

type Watcher = (watched: TeamWatched) => void;

interface Held extends FakeOrganization {
	log: { seq: number; event: Record<string, unknown> }[];
	watchers: Set<{ after: number; send: Watcher }>;
	/** The log began again: the next watcher answer says it missed some. */
	gap: boolean;
	away?: boolean;
	/** The messages an owner took down, each by its conversation and number. */
	takenDown?: Set<string>;
}

const NOT_SENT: TeamRefused = { refused: { reason: "not_sent" } };

const lastSeq = (org: Held) => org.log[org.log.length - 1]?.seq ?? 0;

const isRefused = (document: unknown): document is { refused: string } =>
	typeof document === "object" && document !== null && "refused" in document;

/** A host's refusal, as the device client hands it over. */
const handed = (refusal: unknown): TeamRefused => readTeamError({ code: "team_refused", refusal });

/** A kept change as the command it went as. */
function sentAgain(kept: TeamUnsentChange): TeamCommand {
	const author = { author: "", clientId: kept.message };
	switch (kept.change) {
		case "post":
			return {
				do: "post",
				conversation: kept.conversation,
				...(kept.thread === undefined ? {} : { thread: kept.thread }),
				body: kept.body ?? "",
				mentions: kept.mentions ?? [],
				clientId: kept.message,
			};
		case "edit":
			return { do: "edit", conversation: kept.conversation, seq: kept.seq ?? 0, body: kept.body ?? "", target: author };
		case "delete":
			return { do: "delete", conversation: kept.conversation, seq: kept.seq ?? 0, target: author };
	}
}

const refused = (reason: string, why?: unknown) => ({
	refused: reason,
	...(why === undefined ? {} : { why }),
});

/** A message as the wire writes it: the core calls a delivery's reason its
 * `limit`. */
function wireMessage(message: TeamMessage) {
	const { notDelivered, agentDelivery: _delivery, receipt: _receipt, ...rest } = message;
	return {
		...rest,
		onBehalfOf: message.onBehalfOf ?? [],
		...(notDelivered?.length
			? {
					notDelivered: notDelivered.map(({ reason, ...each }) => ({ ...each, limit: reason })),
				}
			: {}),
	};
}

/** Whether a page `read` asks for holds `message`, as the core's `Among`:
 * the top level, one thread's replies, or all of them. */
function among(read: Extract<TeamQuery, { read: "timeline" | "thread" | "messages" }>, message: TeamMessage) {
	switch (read.read) {
		case "timeline":
			return message.threadRoot === undefined;
		case "thread":
			return message.threadRoot === read.root;
		case "messages":
			return true;
	}
}

function page(messages: readonly TeamMessage[], range: TeamRange, limit: number) {
	const sorted = [...messages].sort((a, b) => a.seq - b.seq);
	let picked: TeamMessage[];
	let more: boolean;
	if (range === "latest") {
		picked = sorted.slice(-limit);
		more = sorted.length > picked.length;
	} else if ("before" in range) {
		const before = sorted.filter((each) => each.seq < range.before);
		picked = before.slice(-limit);
		more = before.length > picked.length;
	} else {
		const after = sorted.filter((each) => each.seq > range.after);
		picked = after.slice(0, limit);
		more = after.length > picked.length;
	}
	const receipts = picked.flatMap(({ seq, receipt }) => receipt ? [{ seq, status: receipt }] : []);
	const agentDeliveries = picked.flatMap(({ seq, agentDelivery }) => agentDelivery ? [{ seq, ...agentDelivery }] : []);
	return { answer: "messages", with: { messages: picked.map(wireMessage), more, receipts, agentDeliveries } };
}

/** The fake, and what a test does as someone else in it. */
export interface FakeTeamHost {
	client: TeamClient;
	/** Runs a command as `principal`, as their own app would. */
	act(organization: OrganizationId, principal: PrincipalId, command: TeamCommand): unknown;
	/** The log begins again from its first entry, as after a host restored
	 * from a backup: every watcher is told it missed some. */
	restartLog(organization: OrganizationId): void;
	/** Puts `principal` in a conversation, as another member's
	 * `add_member` would. */
	enter(organization: OrganizationId, conversation: ConversationId, principal: PrincipalId): void;
	/** Lets `person` into the organization, as an owner's app would: whoever
	 * watches is told that the membership changed, and not how. */
	admit(organization: OrganizationId, person: TeamPrincipal): void;
	/** Makes an agent known, as a personal workspace's backend does at the
	 * agent's first message to the person: nobody is told (the core logs
	 * no `AddAgent`). */
	register(organization: OrganizationId, agent: TeamPrincipal): void;
	/** Takes `principal` out of a conversation. */
	leave(organization: OrganizationId, conversation: ConversationId, principal: PrincipalId): void;
	/** Holds every answer to a query until `release` runs, to put events
	 * between a read and its answer. */
	holdQueries(): () => void;
	/** Away, the host answers no change: the device keeps it unsent, as the
	 * real one does, until the host is back and it is sent again. */
	away(organization: OrganizationId, away: boolean): void;
	/** An owner takes message `seq` down: the host empties it for everyone. */
	takeDown(organization: OrganizationId, conversation: ConversationId, seq: number): void;
}

export function createFakeTeamHost(seed: readonly FakeOrganization[]): FakeTeamHost {
	const organizations = new Map<OrganizationId, Held>(
		seed.map((organization) => [
			organization.workspace.id,
			structuredClone({ ...organization, log: [], watchers: new Set(), gap: false }) as Held,
		]),
	);
	let ids = 0;
	let held_: Promise<void> | undefined;

	const held = (organization: OrganizationId) => organizations.get(organization);
	const find = (org: Held, conversation: ConversationId) =>
		org.conversations.find((each) => each.conversation.id === conversation);

	const append = (org: Held, event: Record<string, unknown>) => {
		const seq = lastSeq(org) + 1;
		org.log.push({ seq, event });
		for (const watcher of org.watchers) deliver(org, watcher);
	};

	const deliver = (org: Held, watcher: { after: number; send: Watcher }) => {
		const events = org.log.filter((entry) => entry.seq > watcher.after);
		if (events.length === 0 && !org.gap) return;
		const gap = org.gap;
		org.gap = false;
		watcher.after = lastSeq(org);
		// As the device client hands it over: each message event checked.
		const news = readNews(
			structuredClone({
				news: "watched",
				gap,
				events: events.map((entry) => checked(org, entry.event)),
				more: false,
				dropped: 0,
			}),
		);
		if (news.news === "watched") queueMicrotask(() => watcher.send(news.watched));
	};

	const run = (org: Held, actor: PrincipalId, command: TeamCommand): unknown => {
		switch (command.do) {
			case "create_channel": {
				const taken = org.conversations.find((each) => each.conversation.id === `cnv-${command.clientId}`);
				if (taken) return { reply: "conversation", id: taken.conversation.id };
				if (org.conversations.some((each) => each.conversation.name === command.name))
					return refused("name_taken");
				const conversation: TeamConversation = {
					id: `cnv-${command.clientId}`,
					kind: "channel",
					visibility: command.visibility,
					name: command.name,
					lastSeq: 0,
				};
				org.conversations.push({
					conversation,
					members: [actor],
					messages: [],
					lastReadSeq: 0,
					granted: ["conversation.read", "message.post", "thread.reply", "reaction.add", "mention.person"],
				});
				append(org, { event: "conversation", ...conversation });
				return { reply: "conversation", id: conversation.id };
			}
			case "open_dm": {
				const parties = [actor, command.with].sort() as [PrincipalId, PrincipalId];
				const existing = org.conversations.find(
					(each) =>
						each.conversation.kind === "dm" &&
						each.conversation.parties?.[0] === parties[0] &&
						each.conversation.parties?.[1] === parties[1],
				);
				if (existing) return { reply: "conversation", id: existing.conversation.id };
				if (!find(org, command.via)?.members.includes(command.with))
					return refused("not_shared");
				ids += 1;
				const conversation: TeamConversation = {
					id: `cnv-dm-${ids}`,
					kind: "dm",
					visibility: "private",
					parties,
					lastSeq: 0,
				};
				org.conversations.push({
					conversation,
					members: [...parties],
					messages: [],
					lastReadSeq: 0,
					granted: ["conversation.read", "message.post", "thread.reply", "reaction.add", "mention.person"],
				});
				append(org, { event: "conversation", ...conversation });
				return { reply: "conversation", id: conversation.id };
			}
			case "post": {
				const where = find(org, command.conversation);
				if (!where) return refused("unknown_conversation");
				if (new TextEncoder().encode(command.body).length > MAX_BODY_BYTES)
					return refused("invalid_body", "too_long");
				if (command.thread !== undefined && org.takenDown?.has(`${command.conversation} ${command.thread}`))
					return refused("unknown_message");
				const seq = where.conversation.lastSeq + 1;
				where.conversation.lastSeq = seq;
				const message: TeamMessage = {
					id: `msg-${command.conversation}-${seq}`,
					conversation: command.conversation,
					seq,
					...(command.thread === undefined ? {} : { threadRoot: command.thread }),
					author: actor,
					body: command.body,
					mentions: [...command.mentions],
					clientId: command.clientId,
					createdAtMs: Date.now(),
					replies: 0,
				};
				if (actor === org.workspace.principal && org.workspace.personal && where.conversation.kind === "dm" &&
					org.people.some((person) => person.kind === "agent" && where.members.includes(person.id))) {
					message.receipt = "sent";
					message.agentDelivery = { previouslyTaken: false };
				}
				where.messages.push(message);
				if (command.thread !== undefined) {
					const root = where.messages.find((each) => each.seq === command.thread);
					if (root) root.replies += 1;
				}
				if (actor === org.workspace.principal) where.lastReadSeq = seq;
				append(org, { event: "posted", ...wireMessage(message) });
				return { reply: "posted", seq };
			}
			case "edit":
			case "delete": {
				const where = find(org, command.conversation);
				const message = where?.messages.find((each) => each.seq === command.seq);
				if (!message) return refused("unknown_message");
				if (message.author !== actor) return refused("denied", "no_grant");
				if (command.do === "edit") {
					if (new TextEncoder().encode(command.body).length > MAX_BODY_BYTES)
						return refused("invalid_body", "too_long");
					const receipt = editedReceipt(message, command.body);
					if (receipt === "sent" && deleteAfterRead(message)) message.agentDelivery = { previouslyTaken: true };
					message.receipt = receipt;
					message.body = command.body;
					message.editedAtMs = Date.now();
				} else {
					message.agentDelivery = deleteAfterRead(message) ? { previouslyTaken: true, retractionTaken: false } : undefined;
					message.receipt = undefined;
					message.body = "";
					message.deletedAtMs = Date.now();
					message.reactions = [];
				}
				append(org, { event: command.do === "edit" ? "edited" : "deleted", ...wireMessage(message) });
				return { reply: "done" };
			}
			case "react": {
				const where = find(org, command.conversation);
				const message = where?.messages.find((each) => each.seq === command.seq);
				if (!message) return refused("unknown_message");
				const reactions = [...(message.reactions ?? [])];
				const index = reactions.findIndex((reaction) => reaction.emoji === command.emoji);
				const by = new Set(index < 0 ? [] : reactions[index].by);
				if (command.on) by.add(actor);
				else by.delete(actor);
				if (index < 0) {
					if (by.size) reactions.push({ emoji: command.emoji, by: [...by] });
				} else if (by.size === 0) reactions.splice(index, 1);
				else reactions[index] = { emoji: command.emoji, by: [...by] };
				message.reactions = reactions;
				append(org, { event: "reacted", conversation: command.conversation, seq: command.seq, reactions });
				return { reply: "done" };
			}
			case "mark_read": {
				const where = find(org, command.conversation);
				if (!where) return refused("unknown_conversation");
				if (actor === org.workspace.principal) {
					where.lastReadSeq = Math.max(where.lastReadSeq, Math.min(command.seq, where.conversation.lastSeq));
				} else if (org.workspace.personal && where.conversation.kind === "dm" && where.members.includes(actor) &&
					org.people.some((person) => person.kind === "agent" && person.id === actor)) {
					for (const message of where.messages) {
						if (message.seq > command.seq || message.author !== org.workspace.principal) continue;
						if (message.agentDelivery?.retractionTaken === false) message.agentDelivery.retractionTaken = true;
						if (message.receipt === "sent") message.receipt = "read";
					}
					for (const watcher of org.watchers) {
						org.gap = true;
						deliver(org, watcher);
					}
				}
				return { reply: "done" };
			}
			// Only a personal workspace's host brings this backend's agents in
			// (#2651): a team host has no such feature.
			case "register_agent":
			case "seat_agent":
				return refused("feature_missing");
		}
	};

	const answer = (org: Held, query: TeamQuery): unknown => {
		const viewer = org.workspace.principal;
		switch (query.read) {
			case "conversations": {
				const readable = org.conversations
					.filter((each) => each.members.includes(viewer))
					.sort((a, b) => a.conversation.id.localeCompare(b.conversation.id))
					.filter((each) => query.after === undefined || each.conversation.id > query.after);
				const items = readable.slice(0, query.limit).map((each) => ({
					conversation: each.conversation,
					lastReadSeq: each.lastReadSeq,
					unread: each.conversation.lastSeq - each.lastReadSeq,
					mentions: each.messages.filter(
						(message) => message.seq > each.lastReadSeq && message.mentions.includes(viewer),
					).length,
				}));
				const next = readable.length > items.length ? items[items.length - 1]?.conversation.id : undefined;
				return { answer: "conversations", with: { items, ...(next ? { next } : {}) } };
			}
			// A personal workspace's list: a team host has no such feature.
			case "recent":
			case "direct_with":
				return refused("feature_missing");
			case "timeline":
			case "thread":
			case "messages": {
				const where = find(org, query.conversation);
				if (!where?.members.includes(viewer)) return refused("unknown_conversation");
				const messages = where.messages.filter((each) => among(query, each));
				return page(messages, query.range, query.limit);
			}
			case "granted":
				return {
					answer: "granted",
					with:
						query.resource.kind === "organization"
							? org.granted
							: (find(org, query.resource.id)?.granted ?? []),
				};
			case "people":
				return { answer: "people", with: org.people };
			case "channel_members": {
				// As the core lists them: in principal id order after `after`,
				// only to whoever reads the conversation.
				const where = find(org, query.conversation);
				if (!where?.members.includes(viewer)) return refused("unknown_conversation");
				const after = [...where.members].sort().filter((each) => query.after === undefined || each > query.after);
				const members = after.slice(0, query.limit);
				const next = after.length > members.length ? members[members.length - 1] : undefined;
				return {
					answer: "channel_members",
					with: {
						members: members.map((principal) => ({ principal, roles: ["conversation.member"] })),
						...(next ? { next } : {}),
					},
				};
			}
		}
	};

	/** A message as the device client hands it over, checked. */
	const checked = (org: Held, document: unknown): unknown => {
		if (typeof document !== "object" || document === null || !("author" in document)) return document;
		const author = org.people.find((person) => person.id === (document as { author: unknown }).author);
		if ("deletedAtMs" in document && org.takenDown?.has(`${(document as TeamMessage).conversation} ${(document as TeamMessage).seq}`))
			return { ...document, shownAs: "removed" };
		return { ...document, shownAs: author?.kind === "agent" ? "agent" : "signed" };
	};
	/** A query's answer in the device client's form. People are not a read
	 * the device client makes of a host (they come from the log it
	 * followed): handed over as is. */
	const shown = (org: Held, query: TeamQuery, document: unknown): TeamAnswer | TeamRefused => {
		if (isRefused(document)) return handed(document);
		if (query.read === "people") {
			const { with: body } = document as { with: unknown };
			// The log is read to its end for it, and holds.
			return {
				answer: "people",
				people: body as readonly TeamPrincipal[],
				checked: { membershipConflict: false },
			};
		}
		const read = document as { answer: string; with: { messages?: unknown[] } };
		if (read.answer === "messages" && read.with.messages) {
			read.with.messages = read.with.messages.map((message) => checked(org, message));
		}
		return readShown({ read, keyUse: "own" });
	};

	const client: TeamClient = {
		workspaces: async () => [...organizations.values()].map((org) => org.workspace),
		// This host keeps no record of what an app checked: there is always
		// one to reset.
		// The name this host gives in its hello: the one it was seeded with,
		// and none for a workspace seeded without.
		unsent: async (organization) => {
			const org = held(organization);
			return org ? structuredClone(org.unsent ?? []) : handed(refused("not_in_organization"));
		},
		tryAgain: async (organization, message) => {
			const org = held(organization);
			const kept = org?.unsent?.find((each) => each.message === message);
			if (!org || !kept) return null;
			if (org.away) return NOT_SENT;
			org.unsent = org.unsent?.filter((each) => each !== kept);
			const reply = structuredClone(run(org, org.workspace.principal, sentAgain(kept)));
			return isRefused(reply) ? handed(reply) : readReplied({ reply, keyUse: "own" });
		},
		tryAllAgain: async (organization, except) => {
			const org = held(organization);
			if (!org) return handed(refused("not_in_organization"));
			const all = (org.unsent ?? []).filter((each) => !except.includes(each.conversation));
			if (org.away) return { answered: 0, refused: [], unsent: all.length };
			org.unsent = org.unsent?.filter((each) => except.includes(each.conversation)) ?? [];
			const refusedHere = all.flatMap((kept) => {
				const reply = run(org, org.workspace.principal, sentAgain(kept));
				return isRefused(reply) ? [{ message: kept.message, notice: handed(reply).refused }] : [];
			});
			return { answered: all.length - refusedHere.length, refused: refusedHere, unsent: 0 };
		},
		hello: async (organization) => {
			const name = held(organization)?.workspace.name;
			return name === undefined ? handed(refused("unavailable")) : { name };
		},
		resetMemory: async (organization) =>
			held(organization) ? { reply: "done" } : handed(refused("not_in_organization")),
		// This host never went back: nothing is left to sign again.
		signAgain: async (organization) =>
			held(organization) ? { signed: 0 } : handed(refused("not_in_organization")),
		// This host takes a message down as its owner asks: the watch tells
		// what became of it, as a real host's would.
		takeDown: async (organization) =>
			held(organization) ? { reply: "done" } : handed(refused("not_in_organization")),
		query: async (organization, query) => {
			const org = held(organization);
			if (!org) return handed(refused("not_in_organization"));
			// Answered as the host is now; handed over when a test lets it.
			const document = shown(org, query, structuredClone(answer(org, query)));
			if (held_) await held_;
			return document;
		},
		command: async (organization, command) => {
			const org = held(organization);
			const unsent = org?.away && keptChange(command);
			// As the device: another change to the message waits for the one kept.
			if (org && unsent && org.unsent?.some((each) => each.message === unsent.message))
				return { refused: { reason: "earlier_not_sent" } };
			if (org && unsent) {
				org.unsent = [...(org.unsent ?? []), unsent];
				return NOT_SENT;
			}
			const reply = structuredClone(
				org ? run(org, org.workspace.principal, command) : refused("not_in_organization"),
			);
			return isRefused(reply) ? handed(reply) : readReplied({ reply, keyUse: "own" });
		},
		// From now on: where the watch stands stays here, as the host's cursor
		// stays in Rust.
		watch: (organization, onWatched) => {
			const org = held(organization);
			if (!org) return () => {};
			const watcher = { after: lastSeq(org), send: onWatched };
			org.watchers.add(watcher);
			deliver(org, watcher);
			return () => org.watchers.delete(watcher);
		},
	};

	return {
		client,
		act: (organization, principal, command) => {
			const org = held(organization);
			return org ? run(org, principal, command) : refused("not_in_organization");
		},
		away: (organization, away) => {
			const org = held(organization);
			if (org) org.away = away;
		},
		takeDown: (organization, conversation, seq) => {
			const org = held(organization);
			const message = org && find(org, conversation)?.messages.find((each) => each.seq === seq);
			if (!org || !message) return;
			org.takenDown = (org.takenDown ?? new Set()).add(`${conversation} ${seq}`);
			Object.assign(message, { body: "", mentions: [], reactions: [], deletedAtMs: Date.now() });
			append(org, { event: "deleted", ...wireMessage(message) });
		},
		restartLog: (organization) => {
			const org = held(organization);
			if (!org) return;
			org.log = [];
			org.gap = true;
			for (const watcher of org.watchers) {
				watcher.after = 0;
				deliver(org, watcher);
			}
		},
		enter: (organization, conversation, principal) => {
			const org = held(organization);
			const where = org && find(org, conversation);
			if (!org || !where || where.members.includes(principal)) return;
			where.members.push(principal);
			append(org, { event: "entered", conversation, principal });
		},
		admit: (organization, person) => {
			const org = held(organization);
			if (!org) return;
			org.people = [...org.people.filter((each) => each.id !== person.id), person];
			append(org, { event: "members" });
		},
		register: (organization, agent) => {
			const org = held(organization);
			if (org) org.people = [...org.people.filter((each) => each.id !== agent.id), agent];
		},
		leave: (organization, conversation, principal) => {
			const org = held(organization);
			const where = org && find(org, conversation);
			if (!org || !where?.members.includes(principal)) return;
			where.members = where.members.filter((each) => each !== principal);
			append(org, { event: "left", conversation, principal });
		},
		holdQueries: () => {
			let release = () => {};
			held_ = new Promise<void>((resolve) => {
				release = resolve;
			});
			return () => {
				held_ = undefined;
				release();
			};
		},
	};
}
