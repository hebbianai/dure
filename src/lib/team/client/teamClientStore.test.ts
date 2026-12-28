import { describe, expect, it, vi } from "vitest";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import type { TeamAnswer, TeamChecked, TeamQuery, TeamRefused, TeamUnsentChange, TeamWatched } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { threadKey } from "@/lib/team/client/workspaceState";
import { flowsWorkspaces } from "@/lib/team/flows/workspaceHalf";
import { conversationKey, conversationOf, conversationTitle, type TeamMessage } from "@/lib/team/teamModel";

const DESIGN = conversationKey("org-studio", "cnv-design");
const POST = ["conversation.read", "message.post", "thread.reply", "reaction.add", "mention.person"];

const message = (seq: number, author: string, extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: `msg-${seq}`,
	conversation: "cnv-design",
	seq,
	author,
	body: `message ${seq}`,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: seq,
	replies: 0,
	...extra,
});

function seed(): FakeOrganization[] {
	return [
		{
			workspace: { id: "org-studio", name: "Studio", personal: false, principal: "prn-mina" },
			granted: ["organization.read", "conversation.create", "dm.open"],
			people: [
				{ kind: "person", id: "prn-mina", name: "Mina", handle: "mina" },
				{ kind: "person", id: "prn-ray", name: "Ray", handle: "ray" },
			],
			conversations: [
				{
					conversation: { id: "cnv-design", kind: "channel", visibility: "open", name: "design", lastSeq: 2 },
					members: ["prn-mina", "prn-ray"],
					messages: [message(1, "prn-ray", { replies: 1 }), message(2, "prn-ray", { threadRoot: 1 })],
					lastReadSeq: 2,
					granted: POST,
				},
			],
		},
	];
}

/** Holds what it is given until it is let go. */
const held = <T,>() => {
	let release: (value: T) => void = () => {};
	const given = new Promise<T>((resolve) => {
		release = resolve;
	});
	return { given, release };
};

/** A window whose visibility a test sets. */
function windowShown(visible = true) {
	const listeners = new Set<() => void>();
	const visibility: PageVisibility = {
		visible: () => visible,
		onChange(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
	return {
		visibility,
		set(next: boolean) {
			visible = next;
			for (const listener of listeners) listener();
		},
	};
}

async function started(options: Parameters<typeof createTeamClientStore>[1] = {}) {
	const host = createFakeTeamHost(seed());
	const store = createTeamClientStore(host.client, { visibility: windowShown().visibility, ...options });
	await store.start();
	return { host, store, held: () => store.getState().workspaces.get("org-studio") };
}

const marksSent = (command: { mock: { calls: unknown[][] } }) =>
	command.mock.calls.flatMap(([, sent]) => {
		const change = sent as { do: string; seq?: number };
		return change.do === "mark_read" ? [change.seq] : [];
	});

describe("the team client store over a fake host", () => {
	it("keeps another workspace's state and watch when a read or a watch finds one removed", async () => {
		for (const how of ["read", "watch"] as const) {
			const [studio] = seed();
			const other = { ...studio, workspace: { ...studio.workspace, id: "org-other", name: "Other" } };
			const host = createFakeTeamHost([studio, other]);
			let removed = false;
			const stops = new Map<string, ReturnType<typeof vi.fn>>();
			const tells = new Map<string, (watched: TeamWatched) => void>();
			const client: TeamClient = {
				...host.client,
				workspaces: async () =>
					(await host.client.workspaces()).filter((each) => !removed || each.id !== "org-studio"),
				query: async (organization, query) =>
					removed && organization === "org-studio"
						? { refused: { reason: "removed" } }
						: host.client.query(organization, query),
				watch: (organization, onWatched) => {
					tells.set(organization, onWatched);
					const stop = vi.fn(host.client.watch(organization, onWatched));
					stops.set(organization, stop);
					return stop;
				},
			};
			const store = createTeamClientStore(client, { visibility: windowShown().visibility });
			await store.start();
			await store.show("org-other", "cnv-design");
			const kept = store.getState().workspaces.get("org-other");
			const listing = vi.spyOn(client, "workspaces");
			removed = true;
			if (how === "watch") tells.get("org-studio")?.({ gap: true, events: [], removed: true });
			else void store.show("org-studio", "cnv-design");
			await vi.waitFor(() => expect(store.getState().workspaces.has("org-studio"), how).toBe(false));
			expect(stops.get("org-studio"), how).toHaveBeenCalledTimes(1);
			expect(stops.get("org-other"), how).not.toHaveBeenCalled();
			expect(store.getState().workspaces.get("org-other")?.timelines, how).toBe(kept?.timelines);
			// Listed again once for each refusal on its way, and then no more.
			const lists = listing.mock.calls.length;
			await new Promise((resume) => setTimeout(resume, 30));
			expect(listing.mock.calls.length, how).toBe(lists);
			store.stop();
		}
	});

	it("reads a workspace found removed no more, though a re-read after a gap was under way", async () => {
		const host = createFakeTeamHost(seed());
		let reachable = true;
		let removed = false;
		let tell: ((watched: TeamWatched) => void) | undefined;
		const query = vi.fn((organization: string, asked: Parameters<TeamClient["query"]>[1]) =>
			reachable ? host.client.query(organization, asked) : Promise.reject(new Error("offline")),
		);
		const client: TeamClient = {
			...host.client,
			workspaces: async () => (removed ? [] : host.client.workspaces()),
			query,
			watch: (organization, onWatched) => {
				tell = onWatched;
				return host.client.watch(organization, onWatched);
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		reachable = false;
		tell?.({ gap: true, events: [] });
		await vi.waitFor(() => expect(store.getState().workspaces.get("org-studio")?.stale).toBe(true));
		removed = true;
		tell?.({ gap: true, events: [], removed: true });
		await vi.waitFor(() => expect(store.getState().workspaces.size).toBe(0));
		// Reads already on their way end; none starts after.
		await new Promise((resume) => setTimeout(resume, 40));
		const asked = query.mock.calls.length;
		await new Promise((resume) => setTimeout(resume, 80));
		expect(query.mock.calls.length).toBe(asked);
		store.stop();
	});

	it("leaves one watch a workspace when a start and a refresh cross", async () => {
		const host = createFakeTeamHost(seed());
		let listFirst: (() => void) | undefined;
		let calls = 0;
		const stops: ReturnType<typeof vi.fn>[] = [];
		const client: TeamClient = {
			...host.client,
			workspaces: async () => {
				calls += 1;
				// The start's list comes after the refresh's.
				if (calls === 1) await new Promise<void>((resume) => (listFirst = resume));
				return host.client.workspaces();
			},
			watch: (organization, onWatched) => {
				const stop = vi.fn(host.client.watch(organization, onWatched));
				stops.push(stop);
				return stop;
			},
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		const starting = store.start();
		await store.refresh();
		expect(stops).toHaveLength(1);
		listFirst?.();
		await starting;
		expect(stops).toHaveLength(2);
		expect(stops[0]).toHaveBeenCalledTimes(1);
		expect(stops[1]).not.toHaveBeenCalled();
		store.stop();
		expect(stops[1]).toHaveBeenCalledTimes(1);
	});

	it("lists nothing again once stopped", async () => {
		const { host, store } = await started();
		const listing = vi.spyOn(host.client, "workspaces");
		const watch = vi.spyOn(host.client, "watch");
		store.stop();
		await store.refresh();
		expect(listing).not.toHaveBeenCalled();
		expect(watch).not.toHaveBeenCalled();
	});

	it("reads every joined workspace: conversations, people and grants", async () => {
		const { held } = await started();
		expect([...(held()?.listed.keys() ?? [])]).toEqual(["cnv-design"]);
		expect(held()?.people.get("prn-ray")?.name).toBe("Ray");
		expect(held()?.granted).toContain("conversation.create");
		expect(held()?.conversationGrants.get("cnv-design")).toEqual(POST);
	});

	it("refreshes delivery facts after editing and retracting a personal message", async () => {
		const [org] = seed();
		org.workspace = { ...org.workspace, personal: true };
		org.people = [org.people[0], { kind: "agent", id: "prn-ray", owner: "prn-mina", name: "Ray", handle: "ray", mentionableBy: "owner" }];
		const place = org.conversations[0];
		const conversation = place.conversation.id;
		place.conversation = { id: conversation, kind: "dm", visibility: "private", lastSeq: 0 };
		place.messages = [];
		const host = createFakeTeamHost([org]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", conversation);
		const current = () => store.getState().workspaces.get("org-studio")?.timelines.get(conversation)?.messages[0];
		const target = { author: "prn-mina", clientId: "c-1" };
		host.act("org-studio", "prn-mina", { do: "post", conversation, clientId: target.clientId, body: "Original", mentions: [] });
		await vi.waitFor(() => expect(current()).toMatchObject({ receipt: "sent", agentDelivery: { previouslyTaken: false } }));
		host.act("org-studio", "prn-ray", { do: "mark_read", conversation, seq: 1 });
		await vi.waitFor(() => expect(current()?.receipt).toBe("read"));
		host.act("org-studio", "prn-mina", { do: "edit", conversation, seq: 1, target, body: "Changed" });
		await vi.waitFor(() => expect(current()).toMatchObject({ receipt: "sent", agentDelivery: { previouslyTaken: true } }));
		host.act("org-studio", "prn-ray", { do: "mark_read", conversation, seq: 1 });
		await vi.waitFor(() => expect(current()?.receipt).toBe("read"));
		host.act("org-studio", "prn-mina", { do: "delete", conversation, seq: 1, target });
		await vi.waitFor(() => expect(current()?.agentDelivery?.retractionTaken).toBe(false));
		expect(current()?.receipt).toBeUndefined();
		host.act("org-studio", "prn-ray", { do: "mark_read", conversation, seq: 1 });
		await vi.waitFor(() => expect(current()?.agentDelivery?.retractionTaken).toBe(true));
		store.stop();
	});

	it("refreshes delivery facts in a personal thread without the timeline open", async () => {
		const [org] = seed();
		org.workspace = { ...org.workspace, personal: true };
		const conversation = "cnv-design";
		org.conversations[0].messages[1] = message(2, "prn-mina", {
			threadRoot: 1, receipt: "read", agentDelivery: { previouslyTaken: false },
		});
		const host = createFakeTeamHost([org]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", conversation, 1);
		const current = () => store.getState().workspaces.get("org-studio")?.threads.get(threadKey(conversation, 1))?.messages[0];
		const target = { author: "prn-mina", clientId: "c-2" };
		expect(current()?.receipt).toBe("read");
		host.act("org-studio", "prn-mina", { do: "edit", conversation, seq: 2, target, body: "Updated reply" });
		await vi.waitFor(() => expect(current()).toMatchObject({ receipt: "sent", agentDelivery: { previouslyTaken: true } }));
		host.act("org-studio", "prn-mina", { do: "delete", conversation, seq: 2, target });
		await vi.waitFor(() => expect(current()?.agentDelivery?.retractionTaken).toBe(false));
		store.stop();
	});

	it("reads a shown conversation and its thread, and keeps them current from the watch", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		await store.show("org-studio", "cnv-design", 1);
		expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.seq)).toEqual([1]);
		expect(held()?.members.get("cnv-design")).toEqual(["prn-mina", "prn-ray"]);
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "@mina look", mentions: ["prn-mina"], clientId: "x" });
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", thread: 1, body: "and here", mentions: [], clientId: "y" });
		await vi.waitFor(() => expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.seq)).toEqual([1, 3]));
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 2, mentions: 1 });
		// The root's reply count is read again, not guessed.
		await vi.waitFor(() => expect(held()?.timelines.get("cnv-design")?.messages[0].replies).toBe(2));
	});

	it("tells each applied watch batch, with the workspace as held before and after it", async () => {
		const { host, store, held } = await started();
		const batches: Parameters<Parameters<typeof store.observeWatched>[0]>[0][] = [];
		const stop = store.observeWatched((batch) => batches.push(batch));
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "@mina look", mentions: ["prn-mina"], clientId: "x" });
		await vi.waitFor(() => expect(batches.some((batch) => batch.watched.events.length > 0)).toBe(true));
		const batch = batches.find((each) => each.watched.events.length > 0);
		expect(batch?.organization).toBe("org-studio");
		expect(batch?.before.listed.get("cnv-design")?.conversation.lastSeq).toBe(2);
		expect(batch?.after.listed.get("cnv-design")?.conversation.lastSeq).toBe(3);
		expect(batch?.after).toBe(held());
		stop();
		const told = batches.length;
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "later", mentions: [], clientId: "y" });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(4));
		expect(batches).toHaveLength(told);
	});

	it("tells each place read here, and shows read what was read elsewhere without telling the host", async () => {
		const { host, store, held } = await started({ readMarkMs: 0 });
		await store.show("org-studio", "cnv-design");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "one", mentions: [], clientId: "o" });
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "two", mentions: ["prn-mina"], clientId: "t" });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 2, mentions: 1 }));
		const told: unknown[] = [];
		const stop = store.observeReadMarks((mark) => told.push(mark));
		const command = vi.spyOn(host.client, "command");
		store.heardReadMark({ organization: "org-studio", conversation: "cnv-design", seq: 3 });
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1, mentions: 1 });
		expect(told).toEqual([]);
		expect(command).not.toHaveBeenCalled();
		await store.markRead("org-studio", "cnv-design", 4);
		expect(told).toEqual([{ organization: "org-studio", conversation: "cnv-design", seq: 4 }]);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 0, mentions: 0 });
		stop();
	});

	it("keeps a place another store read over news and a list read that come after it (#2970)", async () => {
		const { host, store, held } = await started({ readMarkMs: 0 });
		await store.show("org-studio", "cnv-design");
		const command = vi.spyOn(host.client, "command");
		// The other store had the message first: this one hears the place
		// before the message itself.
		store.heardReadMark({ organization: "org-studio", conversation: "cnv-design", seq: 3 });
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "one", mentions: [], clientId: "o" });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3));
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 0, lastReadSeq: 3 });
		// The host was not told yet when the list is read again.
		await store.refresh("org-studio");
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 0, lastReadSeq: 3 });
		expect(marksSent(command)).toEqual([]);
	});

	it("reads who is in a workspace again when asked, once for asks that come together", async () => {
		const { host, store, held } = await started();
		const query = vi.spyOn(host.client, "query");
		for (let asked = 0; asked < 3; asked += 1) store.readPeople("org-studio");
		await vi.waitFor(() => expect(query.mock.calls.map(([, asked]) => asked)).toEqual([{ read: "people" }]));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(query).toHaveBeenCalledTimes(1);
		expect(held()?.people.get("prn-ray")?.name).toBe("Ray");
	});

	it("names an agent the host let in without telling, once it writes to the person (#2958)", async () => {
		const { host, store } = await started();
		host.register("org-studio", { kind: "agent", id: "prn-scout", name: "Scout", handle: "scout", owner: "prn-mina" });
		const opened = host.act("org-studio", "prn-scout", { do: "open_dm", with: "prn-mina", via: "cnv-design" }) as {
			id: string;
		};
		host.act("org-studio", "prn-scout", { do: "post", conversation: opened.id, body: "done", mentions: [], clientId: "s-1" });
		await vi.waitFor(() => {
			const snapshot = channelsSnapshot(store.getState(), "org-studio");
			const dm = snapshot.conversations.get("org-studio")?.find((listed) => listed.conversation.id === opened.id);
			expect(dm && conversationTitle(snapshot, dm.conversation)).toBe("Scout");
		});
	});

	it("asks who is in once about an author the people never name, however often it writes", async () => {
		const { host, store, held } = await started();
		const query = vi.spyOn(host.client, "query");
		const peopleReads = () => query.mock.calls.filter(([, asked]) => asked.read === "people").length;
		const post = (clientId: string) =>
			host.act("org-studio", "prn-ghost", { do: "post", conversation: "cnv-design", body: "hi", mentions: [], clientId });
		post("g-1");
		await vi.waitFor(() => expect(peopleReads()).toBe(1));
		post("g-2");
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(4));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(peopleReads()).toBe(1);
		store.stop();
	});

	it("asks again for who is in while the host is busy", async () => {
		const { host, store, held } = await started({ retryMs: 1 });
		const passOn = host.client.query.bind(host.client);
		let refused = false;
		const query = vi.spyOn(host.client, "query").mockImplementation(async (organization, asked) => {
			if (asked.read !== "people" || refused) return passOn(organization, asked);
			refused = true;
			return { refused: { reason: "busy", retryAfterMs: 1 } };
		});
		store.readPeople("org-studio");
		const peopleReads = () => query.mock.calls.filter(([, asked]) => asked.read === "people");
		await vi.waitFor(() => expect(peopleReads()).toHaveLength(2));
		expect(held()?.people.get("prn-ray")?.name).toBe("Ray");
	});

	it("reads everything again after a watch gap", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "while away", mentions: [], clientId: "z" });
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.body)).toContain("while away");
	});

	it("says what the host refused, and reads an unreachable host as a refusal", async () => {
		const { store } = await started();
		await store.show("org-studio", "cnv-design");
		expect(await store.send("org-studio", { do: "edit", conversation: "cnv-design", seq: 1, body: "mine now", target: { author: "prn-ray", clientId: "c-1" } })).toEqual({
			taken: false,
			notice: { reason: "denied" },
		});
		expect(
			await store.send("org-studio", { do: "post", conversation: "cnv-design", body: "x".repeat(17 * 1024), mentions: [], clientId: "big" }),
		).toEqual({ taken: false, notice: { reason: "invalid_body.too_long" } });
		const offline: TeamClient = {
			workspaces: async () => [{ id: "org-studio", name: "Studio", personal: false, principal: "prn-mina" }],
			query: async () => {
				throw new Error("offline");
			},
			command: async () => {
				throw new Error("offline");
			},
			resetMemory: async () => {
				throw new Error("offline");
			},
			signAgain: async () => {
				throw new Error("offline");
			},
			hello: async () => {
				throw new Error("offline");
			},
			unsent: async () => {
				throw new Error("offline");
			},
			tryAgain: async () => {
				throw new Error("offline");
			},
			tryAllAgain: async () => {
				throw new Error("offline");
			},
			takeDown: async () => {
				throw new Error("offline");
			},
			watch: () => () => {},
		};
		const cut = createTeamClientStore(offline);
		await cut.start();
		expect(
			await cut.takeDown("org-studio", {
				conversation: "cnv-design",
				seq: 1,
				target: { author: "prn-ray", clientId: "c-1" },
			}),
		).toEqual({ taken: false, notice: { reason: "unavailable" } });
		expect(await cut.send("org-studio", { do: "react", conversation: "cnv-design", seq: 1, emoji: "👍", on: true })).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
		});
	});
});

describe("the store's reads and the watch together", () => {
	it("keeps an event that came while a read was on its way", async () => {
		const { host, store, held } = await started();
		const release = host.holdQueries();
		const showing = store.show("org-studio", "cnv-design");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "in between", mentions: ["prn-mina"], clientId: "w" });
		// The watch's event is in before the read's answer.
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3));
		release();
		await showing;
		expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.body)).toEqual(["message 1", "in between"]);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1, mentions: 1 });
	});

	it("follows a log that began again", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "after the restart", mentions: [], clientId: "r" });
		await vi.waitFor(() =>
			expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.body)).toContain("after the restart"),
		);
	});

	it("lists a conversation the person was added to", async () => {
		const { host, held } = await started();
		host.act("org-studio", "prn-ray", { do: "create_channel", name: "secret", visibility: "private", clientId: "s" });
		expect(held()?.listed.has("cnv-s")).toBe(false);
		host.enter("org-studio", "cnv-s", "prn-mina");
		await vi.waitFor(() => expect(held()?.listed.has("cnv-s")).toBe(true));
	});

	it("asks for a root's count again when a reply came during the first read", async () => {
		const { host, store, held } = await started();
		const release = host.holdQueries();
		const showing = store.show("org-studio", "cnv-design");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", thread: 1, body: "late reply", mentions: [], clientId: "lr" });
		// The watch's event is in before the read's answer.
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3));
		release();
		await showing;
		await vi.waitFor(() => expect(held()?.timelines.get("cnv-design")?.messages[0].replies).toBe(2));
	});

	it("reads everything again until a whole read finishes with no new gap", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		const release = host.holdQueries();
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(true));
		host.restartLog("org-studio");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "between gaps", mentions: [], clientId: "bg" });
		release();
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.timelines.get("cnv-design")?.messages.map((each) => each.body)).toContain("between gaps");
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1, conversation: { lastSeq: 3 } });
	});

	it("reads one page of a conversation's members, and keeps that the host has more", async () => {
		const [studio] = seed();
		// 51 in all: one more than a page holds.
		for (let index = 0; index < 49; index += 1)
			studio.conversations[0].members.push(`prn-x${String(index).padStart(2, "0")}`);
		const host = createFakeTeamHost([studio]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");
		const query = vi.spyOn(host.client, "query");
		await store.show("org-studio", "cnv-design");
		expect(query).toHaveBeenCalledWith("org-studio", { read: "channel_members", conversation: "cnv-design", limit: 50 });
		expect(held()?.members.get("cnv-design")).toHaveLength(50);
		// The next page goes on after the last one listed.
		expect(held()?.moreMembers.get("cnv-design")).toBe("prn-x47");
		expect(channelsSnapshot(store.getState(), "org-studio").moreMembers?.has(DESIGN)).toBe(true);
	});

	/** A store over one workspace whose channel has `extra` members past its
	 * own two, in id order after them. */
	const crowded = async (extra: number) => {
		const [studio] = seed();
		const late = Array.from({ length: extra }, (_, index) => `prn-x${String(index).padStart(3, "0")}`);
		studio.conversations[0].members.push(...late);
		const host = createFakeTeamHost([studio]);
		/** What the host answers a members read with, or when, instead of its
		 * own answer at once: `after` is where the page goes on from. */
		const reads = {
			answer: undefined as
				| ((after: string | undefined) => TeamAnswer | TeamRefused | undefined | Promise<TeamAnswer | TeamRefused | undefined>)
				| undefined,
		};
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const own = () => host.client.query(organization, query);
				return query.read === "channel_members" ? ((await reads.answer?.(query.after)) ?? own()) : own();
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const held = () => store.getState().workspaces.get("org-studio");
		const members = () => held()?.members.get("cnv-design") ?? [];
		/** A watch gap, until everything shown is read again. */
		const gap = () =>
			new Promise<void>((done) => {
				let stale = false;
				const stop = store.subscribe(() => {
					if (held()?.stale) stale = true;
					else if (stale) {
						stop();
						done();
					}
				});
				host.restartLog("org-studio");
			});
		return { host, store, held, members, late, reads, gap };
	};

	it("shows a conversation's members a page more at a time, until all are there", async () => {
		const { store, held, members, late } = await crowded(120);
		expect(members()).toHaveLength(50);
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: true });
		expect(members()).toHaveLength(100);
		expect(held()?.moreMembers.has("cnv-design")).toBe(true);
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: true });
		expect(members()).toHaveLength(122);
		expect(new Set(members()).size).toBe(122);
		expect(members()).toContain(late[119]);
		expect(held()?.moreMembers.has("cnv-design")).toBe(false);
	});

	it("keeps every page of members shown through the read after a gap", async () => {
		const { store, members, late, gap } = await crowded(170);
		await store.showMoreMembers("org-studio", "cnv-design");
		const sizes: number[] = [];
		store.subscribe(() => sizes.push(members().length));
		await gap();
		// Never fewer on the way either: the pages are applied as one list.
		expect(new Set(sizes)).toEqual(new Set([100]));
		// And it goes on from its end.
		await store.showMoreMembers("org-studio", "cnv-design");
		expect(members()).toHaveLength(150);
		expect(members()).toContain(late[147]);
	});

	it("brings a page asked for while everything is read again, where the first one now ends elsewhere", async () => {
		const { host, store, members, reads, gap } = await crowded(120);
		const from = store.getState().workspaces.get("org-studio")?.moreMembers.get("cnv-design");
		const click = held<undefined>();
		reads.answer = (after) => (after === from ? click.given : undefined);
		const more = store.showMoreMembers("org-studio", "cnv-design");
		// Someone who sorts before the rest entered: the pages move by one.
		host.enter("org-studio", "cnv-design", "prn-a");
		await gap();
		expect(members()).toHaveLength(100);
		// Brought already, it is not brought again while its own read hangs.
		await gap();
		expect(members()).toHaveLength(100);
		click.release(undefined);
		expect(await more).toEqual({ taken: true });
		expect(members()).toHaveLength(100);
		expect(members()).toContain("prn-a");
		expect(new Set(members()).size).toBe(100);
	});

	it("brings a page asked for after a whole read asked for the first one", async () => {
		const { store, members, reads, gap } = await crowded(120);
		const first = held<undefined>();
		const click = held<TeamRefused>();
		let asked = false;
		reads.answer = (after) => {
			if (after === undefined) {
				asked = true;
				return first.given;
			}
			// The click's own read; the whole read's gets the host's answer.
			const mine = reads.answer;
			reads.answer = undefined;
			return mine ? click.given : undefined;
		};
		const again = gap();
		await vi.waitFor(() => expect(asked).toBe(true));
		const more = store.showMoreMembers("org-studio", "cnv-design");
		first.release(undefined);
		await again;
		expect(members()).toHaveLength(100);
		// Refused in the end, it was brought all the same: nothing to say, and
		// the next whole read keeps it.
		click.release({ refused: { reason: "unavailable" } });
		expect(await more).toEqual({ taken: true });
		await gap();
		expect(members()).toHaveLength(100);
	});

	it("lets a press end once its page was brought another way, and the next one ask for the page after", async () => {
		const { store, held: workspace, members, reads, gap } = await crowded(220);
		const from = workspace()?.moreMembers.get("cnv-design");
		const click = held<undefined>();
		let first = true;
		reads.answer = (after) => {
			if (after !== from || !first) return undefined;
			first = false;
			return click.given;
		};
		const hanging = store.showMoreMembers("org-studio", "cnv-design");
		await gap();
		expect(members()).toHaveLength(100);
		// Its own read still hangs: the page came with the whole read.
		expect(await hanging).toEqual({ taken: true });
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: true });
		expect(members()).toHaveLength(150);
		// The late answer is passed over, and counted for nothing.
		click.release(undefined);
		await new Promise((resume) => setTimeout(resume, 5));
		await gap();
		expect(members()).toHaveLength(150);
	});

	it("lists a first page again of a workspace left and joined anew", async () => {
		const [studio] = seed();
		for (let index = 0; index < 120; index += 1) studio.conversations[0].members.push(`prn-x${index}`);
		const host = createFakeTeamHost([studio]);
		let joined = true;
		const client: TeamClient = {
			...host.client,
			workspaces: async () => (joined ? host.client.workspaces() : []),
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		const members = () => store.getState().workspaces.get("org-studio")?.members.get("cnv-design");
		await store.start();
		await store.show("org-studio", "cnv-design");
		await store.showMoreMembers("org-studio", "cnv-design");
		expect(members()).toHaveLength(100);
		joined = false;
		await store.refresh();
		joined = true;
		await store.refresh();
		await store.show("org-studio", "cnv-design");
		expect(members()).toHaveLength(50);
	});

	it("ends a press whose workspace went meanwhile", async () => {
		const [studio] = seed();
		for (let index = 0; index < 60; index += 1) studio.conversations[0].members.push(`prn-x${index}`);
		const host = createFakeTeamHost([studio]);
		const answer = held<undefined>();
		let joined = true;
		const client: TeamClient = {
			...host.client,
			workspaces: async () => (joined ? host.client.workspaces() : []),
			query: async (organization, query) => {
				if (query.read === "channel_members" && query.after !== undefined) await answer.given;
				return host.client.query(organization, query);
			},
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const press = store.showMoreMembers("org-studio", "cnv-design");
		joined = false;
		await store.refresh();
		answer.release(undefined);
		expect(await press).toEqual({ taken: true });
		expect(store.getState().workspaces.size).toBe(0);
	});

	it("reads the members of a conversation shown after a gap, also where they were refused before", async () => {
		const [studio] = seed();
		const host = createFakeTeamHost([studio]);
		let refuse = true;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) =>
				refuse && query.read === "channel_members"
					? { refused: { reason: "unavailable" } }
					: host.client.query(organization, query),
		};
		const store = createTeamClientStore(client, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const members = () => store.getState().workspaces.get("org-studio")?.members.get("cnv-design");
		expect(members()).toBeUndefined();
		refuse = false;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(members()?.length).toBeGreaterThan(0));
	});

	it("asks once for a page pressed for twice", async () => {
		const { store, members, reads, gap } = await crowded(170);
		let asked = 0;
		reads.answer = () => {
			asked += 1;
			return undefined;
		};
		const press = () => store.showMoreMembers("org-studio", "cnv-design");
		expect(await Promise.all([press(), press()])).toEqual([{ taken: true }, { taken: true }]);
		expect(asked).toBe(1);
		expect(members()).toHaveLength(100);
		await gap();
		expect(members()).toHaveLength(100);
	});

	it("leaves out someone who left while the page that lists them was on its way", async () => {
		const { host, store, members, late, reads } = await crowded(120);
		const answer = held<undefined>();
		const page = { answer: "channel_members", members: late.slice(48, 98), next: late[97] } as const;
		reads.answer = () => answer.given.then(() => page);
		const more = store.showMoreMembers("org-studio", "cnv-design");
		host.leave("org-studio", "cnv-design", late[60]);
		answer.release(undefined);
		await more;
		expect(members()).toHaveLength(99);
		expect(members()).not.toContain(late[60]);
	});

	it("reads past a page that lists nobody, as a host gives one for people who can no longer read", async () => {
		const { store, held, members, late, reads } = await crowded(120);
		const from = held()?.moreMembers.get("cnv-design");
		reads.answer = (after) =>
			after === from ? { answer: "channel_members", members: [], next: late[97] } : undefined;
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: true });
		expect(members()).toHaveLength(72);
		expect(members()).toContain(late[119]);
		expect(held()?.moreMembers.has("cnv-design")).toBe(false);
	});

	it("says why more members could not be read, and keeps the ones held", async () => {
		const { store, members, reads, gap } = await crowded(120);
		reads.answer = (after) => (after === undefined ? undefined : { refused: { reason: "denied" } });
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: false, notice: { reason: "denied" } });
		expect(members()).toHaveLength(50);
		reads.answer = undefined;
		// The page refused is not one shown: a read after a gap leaves it.
		await gap();
		expect(members()).toHaveLength(50);
		expect(await store.showMoreMembers("org-studio", "cnv-design")).toEqual({ taken: true });
		expect(members()).toHaveLength(100);
	});

	it("finds someone to write to past the members page held, keeping no more of it", async () => {
		const [studio] = seed();
		for (let index = 0; index < 60; index += 1)
			studio.conversations[0].members.push(`prn-x${String(index).padStart(2, "0")}`);
		const host = createFakeTeamHost([studio]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		expect(await store.sharedConversation("org-studio", "prn-x55")).toBe("cnv-design");
		expect(await store.sharedConversation("org-studio", "prn-nobody")).toBeUndefined();
		expect(store.getState().workspaces.get("org-studio")?.members.get("cnv-design")).toHaveLength(50);
	});

	it("reads a whole workspace a few reads at a time, as the device client lets it", async () => {
		const [studio] = seed();
		for (let index = 0; index < 6; index += 1) {
			studio.conversations.push({
				...structuredClone(studio.conversations[0]),
				conversation: { ...studio.conversations[0].conversation, id: `cnv-more-${index}`, name: `more-${index}` },
			});
		}
		const host = createFakeTeamHost([studio]);
		let under = 0;
		let most = 0;
		const counting: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				under += 1;
				most = Math.max(most, under);
				await new Promise((resume) => setTimeout(resume, 1));
				try {
					return await host.client.query(organization, query);
				} finally {
					under -= 1;
				}
			},
		};
		const store = createTeamClientStore(counting, { visibility: windowShown().visibility });
		await store.start();
		expect(store.getState().workspaces.get("org-studio")?.conversationGrants.size).toBe(7);
		expect(most).toBeLessThanOrEqual(4);
	});

	it("reads members again after a gap, since an entry it passed over may have changed them", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		const query = vi.spyOn(host.client, "query");
		host.restartLog("org-studio");
		await vi.waitFor(() =>
			expect(query).toHaveBeenCalledWith("org-studio", { read: "channel_members", conversation: "cnv-design", limit: 50 }),
		);
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
	});

	it("stays stale and tries again while the host cannot be reached", async () => {
		const host = createFakeTeamHost(seed());
		let reachable = true;
		const flaky: TeamClient = {
			...host.client,
			query: (organization, query) =>
				reachable ? host.client.query(organization, query) : Promise.reject(new Error("offline")),
		};
		const store = createTeamClientStore(flaky, { retryMs: 5 });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");
		reachable = false;
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "x", mentions: [], clientId: "f" });
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(true));
		await new Promise((resume) => setTimeout(resume, 30));
		expect(held()?.stale).toBe(true);
		reachable = true;
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3);
	});

	it("stays stale while the device client is too busy for some of a whole read", async () => {
		const host = createFakeTeamHost(seed());
		let busy = false;
		let timelines = 0;
		const crowded: TeamClient = {
			...host.client,
			query: (organization, query) => {
				if (query.read !== "timeline") return host.client.query(organization, query);
				if (busy) return Promise.resolve({ refused: { reason: "busy" } });
				timelines += 1;
				return host.client.query(organization, query);
			},
		};
		const store = createTeamClientStore(crowded, { retryMs: 5, busyMs: 1 });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const held = () => store.getState().workspaces.get("org-studio");
		const before = timelines;
		busy = true;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(true));
		await new Promise((resume) => setTimeout(resume, 30));
		expect(held()?.stale).toBe(true);
		busy = false;
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		// The timeline was read again once the client could.
		expect(timelines).toBeGreaterThan(before);
	});

	it("asks the device client a few times at most, a host that is briefly busy once more after its wait, and a long busy host no more", async () => {
		for (const [refusal, calls] of [
			[{ reason: "busy" }, 4],
			[{ reason: "busy", retryAfterMs: 20 }, 2],
			[{ reason: "busy", retryAfterMs: 6_000 }, 1],
		] as const) {
			const host = createFakeTeamHost(seed());
			const crowded: TeamClient = {
				...host.client,
				query: (organization, query) =>
					query.read === "timeline"
						? Promise.resolve({ refused: refusal })
						: host.client.query(organization, query),
			};
			const query = vi.spyOn(crowded, "query");
			const store = createTeamClientStore(crowded, { busyMs: 1 });
			await store.start();
			await store.show("org-studio", "cnv-design");
			expect(query.mock.calls.filter(([, asked]) => asked.read === "timeline")).toHaveLength(calls);
			store.stop();
		}
	});

	it("applies no list of conversations read across a gap over the one read after it", async () => {
		const host = createFakeTeamHost(seed());
		let release: () => void = () => {};
		const held = new Promise<void>((resume) => {
			release = resume;
		});
		let first = true;
		const slow: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				if (query.read !== "conversations" || !first) return host.client.query(organization, query);
				first = false;
				// Answered as the host was, handed over only later.
				const answer = await host.client.query(organization, query);
				await held;
				return answer;
			},
		};
		const store = createTeamClientStore(slow, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		const started = store.start();
		const workspace = () => store.getState().workspaces.get("org-studio");
		await vi.waitFor(() => expect(workspace()).toBeDefined());
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "later", mentions: [], clientId: "l" });
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(workspace()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3));
		release();
		await started;
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
		expect(workspace()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3);
	});

	it("applies a list read across a gap while no later one was applied, as a watch that opens with a gap would", async () => {
		const host = createFakeTeamHost(seed());
		const held: (() => void)[] = [];
		const slow: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				if (query.read !== "conversations") return host.client.query(organization, query);
				const answer = await host.client.query(organization, query);
				await new Promise<void>((resume) => held.push(resume));
				return answer;
			},
		};
		const store = createTeamClientStore(slow, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		const started = store.start();
		const workspace = () => store.getState().workspaces.get("org-studio");
		await vi.waitFor(() => expect(held).toHaveLength(1));
		host.restartLog("org-studio");
		// The gap's re-read asks for its own list, held too.
		await vi.waitFor(() => expect(held).toHaveLength(2));
		// A post after the gap, before either list landed: kept over the
		// older list, which it came after.
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "since", mentions: [], clientId: "s" });
		await new Promise((resume) => setTimeout(resume, 10));
		held[0]();
		await vi.waitFor(() => expect(workspace()?.listed.has("cnv-design")).toBe(true));
		expect(workspace()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3);
		held[1]();
		await started;
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
	});

	it("leaves a host that asks to be left far too long an hour at most, and never asks it in a loop", async () => {
		const host = createFakeTeamHost(seed());
		let busy = false;
		let timelines = 0;
		const crowded: TeamClient = {
			...host.client,
			query: (organization, query) => {
				if (query.read !== "timeline" || !busy) return host.client.query(organization, query);
				timelines += 1;
				return Promise.resolve({ refused: { reason: "busy", retryAfterMs: 1e12 } });
			},
		};
		const store = createTeamClientStore(crowded, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		busy = true;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(timelines).toBe(1));
		await new Promise((resume) => setTimeout(resume, 50));
		expect(timelines).toBe(1);
		store.stop();
	});

	it("shows the conversations a host listed even when it does not page through to the end", async () => {
		const host = createFakeTeamHost(seed());
		const looping: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				// Always the same next page.
				return query.read === "conversations" && "answer" in answer && answer.answer === "conversations"
					? { ...answer, next: "cnv-design" }
					: answer;
			},
		};
		const store = createTeamClientStore(looping, { visibility: windowShown().visibility });
		await store.start();
		expect(store.getState().workspaces.get("org-studio")?.listed.has("cnv-design")).toBe(true);
	});

	it("keeps what a list cut off before its end did not read, and says the record does not hold when a page did", async () => {
		const host = createFakeTeamHost(seed());
		let loop = false;
		const looping: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (!loop || query.read !== "conversations" || !("answer" in answer) || answer.answer !== "conversations")
					return answer;
				// Lists nothing, says the record does not hold, and never ends.
				return { ...answer, items: [], next: "cnv-a", checked: { memoryBroken: true } };
			},
		};
		const store = createTeamClientStore(looping, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");
		expect(held()?.listed.has("cnv-design")).toBe(true);
		loop = true;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.memoryBroken).toBe(true));
		expect(held()?.listed.has("cnv-design")).toBe(true);
		store.stop();
	});

	it("asks a read the device client was too busy for again, a moment later", async () => {
		const host = createFakeTeamHost(seed());
		let refusals = 2;
		const crowded: TeamClient = {
			...host.client,
			query: (organization, query) =>
				query.read === "timeline" && refusals-- > 0
					? Promise.resolve({ refused: { reason: "busy" } })
					: host.client.query(organization, query),
		};
		const query = vi.spyOn(crowded, "query");
		const store = createTeamClientStore(crowded, { busyMs: 1 });
		await store.start();
		await store.show("org-studio", "cnv-design");
		expect(store.getState().workspaces.get("org-studio")?.timelines.get("cnv-design")?.messages).toHaveLength(1);
		expect(query.mock.calls.filter(([, asked]) => asked.read === "timeline")).toHaveLength(3);
	});

	it("keeps the whole list of conversations when a later page of it is refused, and reads it again", async () => {
		const [studio] = seed();
		for (let index = 0; index < 100; index += 1) {
			studio.conversations.push({
				...structuredClone(studio.conversations[0]),
				conversation: { ...studio.conversations[0].conversation, id: `cnv-x${String(index).padStart(3, "0")}` },
			});
		}
		const host = createFakeTeamHost([studio]);
		let refuseLater = false;
		const crowded: TeamClient = {
			...host.client,
			query: (organization, query) =>
				refuseLater && query.read === "conversations" && query.after !== undefined
					? Promise.resolve({ refused: { reason: "busy" } })
					: host.client.query(organization, query),
		};
		const store = createTeamClientStore(crowded, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");
		expect(held()?.listed.size).toBe(101);
		refuseLater = true;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(true));
		await new Promise((resume) => setTimeout(resume, 30));
		expect(held()?.stale).toBe(true);
		expect(held()?.listed.size).toBe(101);
		refuseLater = false;
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.listed.size).toBe(101);
	});

	it("says why it can't tell whether a conversation is shared, when a members read was refused", async () => {
		const host = createFakeTeamHost(seed());
		const unreachable: TeamClient = {
			...host.client,
			query: (organization, query) =>
				query.read === "channel_members"
					? Promise.resolve({ refused: { reason: "unavailable" } })
					: host.client.query(organization, query),
		};
		const store = createTeamClientStore(unreachable, { visibility: windowShown().visibility });
		await store.start();
		expect(await store.sharedConversation("org-studio", "prn-ray")).toEqual({ refused: { reason: "unavailable" } });
		const opened = await channelsActions(store).openDirectMessage("org-studio", "prn-ray");
		expect(opened).toEqual({ taken: false, notice: { reason: "unavailable" } });
	});

	it("leaves no watch behind when stopped before it started", async () => {
		const host = createFakeTeamHost(seed());
		const watch = vi.spyOn(host.client, "watch");
		const store = createTeamClientStore(host.client);
		const starting = store.start();
		store.stop();
		await starting;
		expect(watch).not.toHaveBeenCalled();
	});
});

describe("the view's source over the store", () => {
	it("shows the client state as the view's snapshot, as the joined person", async () => {
		const { store } = await started();
		await store.show("org-studio", "cnv-design");
		const snapshot = channelsSnapshot(store.getState(), "org-studio");
		expect(snapshot.viewer).toBe("prn-mina");
		expect(snapshot.organizations).toEqual([
			{ id: "org-studio", name: "Studio", personal: false, granted: ["organization.read", "conversation.create", "dm.open"] },
		]);
		expect(snapshot.conversations.get("org-studio")?.[0]).toMatchObject({ granted: POST, conversation: { name: "design" } });
		expect(snapshot.messages.get(DESIGN)?.map((each) => each.seq)).toEqual([1]);
		expect(snapshot.directory.get("prn-ray")?.name).toBe("Ray");
	});

	it("sends the view's requests as the contract's commands", async () => {
		const { store, held } = await started();
		const actions = channelsActions(store);
		const created = await actions.createChannel("org-studio", { name: "launch", visibility: "private", clientId: "k1" });
		expect(created).toEqual({ taken: true, conversation: conversationKey("org-studio", "cnv-k1") });
		// Sent again under the same client id, it names the same channel.
		expect(await actions.createChannel("org-studio", { name: "launch", visibility: "private", clientId: "k1" })).toEqual(created);
		expect(await actions.createChannel("org-studio", { name: "design", visibility: "open", clientId: "k2" })).toEqual({
			taken: false,
			notice: { reason: "name_taken" },
		});
		const dm = await actions.openDirectMessage("org-studio", "prn-ray");
		expect(dm).toMatchObject({ taken: true });
		await vi.waitFor(() => expect(held()?.listed.get(dm.taken ? conversationOf(dm.conversation).conversation : "")?.conversation.kind).toBe("dm"));
		expect(await actions.openDirectMessage("org-studio", "prn-ray")).toEqual(dm);
		expect(await actions.post(DESIGN, { body: "hello", mentions: [], files: [] })).toEqual({ taken: true });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(3));
		expect(await actions.post(conversationKey("org-studio", "cnv-nowhere"), { body: "hello", mentions: [], files: [] })).toEqual({
			taken: false,
			notice: { reason: "unknown_conversation" },
		});
	});
});

describe("what crosses the port", () => {
	it("watches with no place to watch from: where the watch stands stays with the device client", async () => {
		const host = createFakeTeamHost(seed());
		const watch = vi.spyOn(host.client, "watch");
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		expect(watch).toHaveBeenCalledTimes(1);
		expect(watch.mock.calls[0]).toEqual(["org-studio", expect.any(Function)]);
	});

	it("hands a new watch only what comes after it, as the device client goes on from its cursor", async () => {
		const host = createFakeTeamHost(seed());
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "before", mentions: [], clientId: "b" });
		const batches: TeamWatched[] = [];
		host.client.watch("org-studio", (watched) => batches.push(watched));
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "after", mentions: [], clientId: "a" });
		await vi.waitFor(() => expect(batches).toHaveLength(1));
		expect(batches[0].events.map((event) => (event.event === "posted" ? event.message.body : event.event))).toEqual([
			"after",
		]);
	});

	it("shows a workspace the hello has not named by its id, and the person's own first once it says", async () => {
		const host = createFakeTeamHost([
			{ ...seed()[0], workspace: { id: "org-unnamed", principal: "prn-mina" } },
			{ ...seed()[0], workspace: { id: "org-own", name: "Mina", personal: true, principal: "prn-mina" } },
		]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		const { organizations } = channelsSnapshot(store.getState(), null);
		expect(organizations.map(({ id, name, personal }) => ({ id, name, personal }))).toEqual([
			{ id: "org-own", name: "Mina", personal: true },
			{ id: "org-unnamed", name: undefined, personal: undefined },
		]);
	});
});

describe("read marks through the store", () => {
	it("shows a conversation read at once, tells the host once, and keeps it over an answer from before", async () => {
		const { host, store, held } = await started();
		await store.show("org-studio", "cnv-design");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "new", mentions: [], clientId: "n" });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1 }));
		const command = vi.spyOn(host.client, "command");
		// A whole read is asked for, and answered as the host was before the mark.
		const release = host.holdQueries();
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(true));
		const marked = channelsActions(store).markRead(DESIGN, 3);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		expect(await marked).toEqual({ taken: true });
		release();
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.listed.get("cnv-design")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		expect(marksSent(command)).toEqual([3]);
	});

	it("gathers the marks of one conversation into one per interval, with the newest place", async () => {
		const { host, store, held } = await started({ readMarkMs: 60 });
		const command = vi.spyOn(host.client, "command");
		for (const body of ["a", "b", "c"]) {
			host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body, mentions: [], clientId: body });
		}
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")?.conversation.lastSeq).toBe(5));
		const marks = [3, 4, 5].map((seq) => store.markRead("org-studio", "cnv-design", seq));
		expect(marksSent(command)).toEqual([3]);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ lastReadSeq: 5, unread: 0 });
		expect(await Promise.all(marks)).toEqual([{ taken: true }, { taken: true }, { taken: true }]);
		expect(marksSent(command)).toEqual([3, 5]);
	});

	it("marks nothing read from a hidden window, until it shows again", async () => {
		const window = windowShown(false);
		const { host, store, held } = await started({ visibility: window.visibility });
		const command = vi.spyOn(host.client, "command");
		host.act("org-studio", "prn-ray", { do: "post", conversation: "cnv-design", body: "unseen", mentions: [], clientId: "u" });
		await vi.waitFor(() => expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1 }));
		const marked = channelsActions(store).markRead(DESIGN, 3);
		await new Promise((resume) => setTimeout(resume, 10));
		expect(marksSent(command)).toEqual([]);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ unread: 1 });
		window.set(true);
		expect(held()?.listed.get("cnv-design")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		expect(await marked).toEqual({ taken: true });
		expect(marksSent(command)).toEqual([3]);
	});

describe("a store that comes after another", () => {
	it("begins with its workspaces in their place and nothing in them, and keeps a name only the host gave", async () => {
		const host = createFakeTeamHost(seed());
		const { client } = host;
		const listed = await client.workspaces();
		// This device's record of one names none: the host's hello does.
		const nameless: TeamClient = {
			...client,
			workspaces: async () => listed.map(({ name: _name, ...workspace }) => workspace),
			hello: async (organization) => ({ name: listed.find((each) => each.id === organization)?.name ?? "" }),
		};
		const first = createTeamClientStore(nameless);
		await first.start();
		await vi.waitFor(() => expect(first.getState().workspaces.get("org-studio")?.workspace.name).toBeTruthy());
		const names = [...first.getState().workspaces.values()].map(({ workspace }) => workspace.name);
		// The host refused what was kept while it was away: these words are
		// nowhere else.
		const long = "x".repeat(20_000);
		host.away("org-studio", true);
		await first.send("org-studio", { do: "post", conversation: "cnv-design", body: long, mentions: [], clientId: "c-long" });
		host.away("org-studio", false);
		await first.tryAgain("org-studio", "c-long");
		first.stop();

		// As the one that comes while team chat is off: it asks no host.
		const off: TeamClient = { ...nameless, hello: async () => ({ refused: { reason: "hosting.off" } }) };
		const next = createTeamClientStore(off, { before: first.getState() });
		const held = () => [...next.getState().workspaces.values()];
		expect(next.getState().read).toBe(true);
		expect(held().map(({ workspace }) => workspace.name)).toEqual(names);
		expect(held().every(({ people, listed: all, timelines }) => people.size + all.size + timelines.size === 0)).toBe(true);
		const started = next.start();
		await vi.waitFor(() => expect(held().map(({ workspace }) => workspace.name)).toEqual(names));
		const words = () => next.getState().workspaces.get("org-studio")?.refused.map(({ body }) => body);
		expect(words()).toEqual([long]);
		await started;
		expect(held().map(({ workspace }) => workspace.name)).toEqual(names);
		expect(words()).toEqual([long]);
		next.stop();
	});
});

describe("the changes a client still keeps", () => {
	it("are followed while the workspace is watched", async () => {
		const host = createFakeTeamHost(seed());
		const change = { conversation: "cnv-design", change: "post" as const, message: "c-kept", body: "B, please." };
		let kept: readonly TeamUnsentChange[] = [change];
		const listeners = new Set<() => void>();
		const client: TeamClient = {
			...host.client,
			unsent: async () => kept,
			onUnsent: (organization, listener) => {
				if (organization !== "org-studio") return () => {};
				listeners.add(listener);
				return () => listeners.delete(listener);
			},
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");
		await vi.waitFor(() => expect(held()?.unsent).toEqual([change]));
		kept = [{ ...change, notSent: { reason: "not_confirmed" } }];
		for (const listener of listeners) listener();
		await vi.waitFor(() => expect(held()?.refused).toMatchObject([{ message: "c-kept", notice: { reason: "not_confirmed" } }]));
		expect(held()?.unsent).toEqual([]);
		expect(listeners.size).toBe(1);
		store.stop();
		expect(listeners.size).toBe(0);
	});
});

describe("a workspace's name and record", () => {
	it("names a workspace its record does not name, from the host's hello", async () => {
		const host = createFakeTeamHost(seed());
		const unnamed: TeamClient = {
			...host.client,
			workspaces: async () =>
				(await host.client.workspaces()).map(({ name: _name, ...workspace }) => workspace),
		};
		const store = createTeamClientStore(unnamed, { visibility: windowShown().visibility });
		await store.start();
		await vi.waitFor(() =>
			expect(store.getState().workspaces.get("org-studio")?.workspace.name).toBe("Studio"),
		);
	});

	it("keeps a record that does not hold until the person resets it, then reads again", async () => {
		const host = createFakeTeamHost(seed());
		let broken = true;
		const checking: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				return broken && "answer" in answer && answer.answer === "messages"
					? { ...answer, checked: { memoryBroken: true } }
					: answer;
			},
			resetMemory: async (organization) => {
				broken = false;
				return host.client.resetMemory(organization);
			},
		};
		const store = createTeamClientStore(checking, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const snapshot = () => channelsSnapshot(store.getState(), "org-studio");
		expect(snapshot().organizations[0].memoryBroken).toEqual({ prompt: false });
		expect(await channelsActions(store).resetMemory("org-studio")).toEqual({ taken: true });
		expect(snapshot().organizations[0].memoryBroken).toBeUndefined();
	});
});

describe("a host that shows something else than this app held", () => {
	/** A host whose answers come with what the app's check found on them. */
	async function checking(found: (query: TeamQuery) => TeamChecked | undefined, organizations = seed()) {
		const host = createFakeTeamHost(organizations);
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				const checked = found(query);
				return checked && "answer" in answer ? ({ ...answer, checked } as TeamAnswer) : answer;
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const organization = () => channelsSnapshot(store.getState(), "org-studio").organizations[0];
		const otherwise = () =>
			(channelsSnapshot(store.getState(), "org-studio").conversations.get("org-studio") ?? [])
				.flatMap((listed) => (listed.placeNotice ? [listed.placeNotice] : []));
		return { host, client, store, organization, otherwise };
	}

	it("says which conversation it lists as another place, until a whole list has it as it was", async () => {
		let altered = true;
		const { host, store, otherwise } = await checking((query) =>
			altered && query.read === "conversations" ? { placeConflicts: [{ id: "cnv-design", told: "private" }] } : undefined,
		);
		expect(otherwise()).toEqual(["told"]);
		// A page of its messages checks nothing of the list: the line stays.
		await store.show("org-studio", "cnv-design");
		expect(otherwise()).toEqual(["told"]);
		altered = false;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(otherwise()).toEqual([]));
		store.stop();
	});

	it("closes a private channel's composer until the person writes anyway, whatever the host goes back to", async () => {
		const organizations = seed();
		organizations[0].conversations[0].conversation = {
			...organizations[0].conversations[0].conversation,
			visibility: "private",
		};
		let told: string | undefined = "open";
		const { host, store, otherwise } = await checking(
			(query) => (told && query.read === "conversations" ? { placeConflicts: [{ id: "cnv-design", told }] } : undefined),
			organizations,
		);
		expect(otherwise()).toEqual(["closed"]);
		const lists = vi.spyOn(host.client, "query");
		const listedAgain = async (as: string | undefined) => {
			told = as;
			lists.mockClear();
			host.restartLog("org-studio");
			await vi.waitFor(() => expect(lists.mock.calls.some(([, asked]) => asked.read === "conversations")).toBe(true));
		};
		await listedAgain(undefined);
		expect(otherwise()).toEqual(["closed"]);
		channelsActions(store).writeAnyway(DESIGN);
		expect(otherwise()).toEqual([]);
		await listedAgain("a direct conversation");
		await vi.waitFor(() => expect(otherwise()).toEqual(["closed"]));
		store.stop();
	});

	it("keeps what the watch told over the answer to a read asked before it", async () => {
		const host = createFakeTeamHost(seed());
		let watched: ((watched: TeamWatched) => void) | undefined;
		// Who is in, read again after the watch told it, says it too.
		let told = false;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const after = told;
				const answer = await host.client.query(organization, query);
				return after && query.read === "people" && "answer" in answer
					? ({ ...answer, checked: { membershipConflict: true } } as TeamAnswer)
					: answer;
			},
			watch: (_organization, onWatched) => {
				watched = onWatched;
				return () => {};
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		const release = host.holdQueries();
		// The list and the people are asked for, and the watch is first.
		const starting = store.start();
		await vi.waitFor(() => expect(watched).toBeDefined());
		told = true;
		watched?.({
			gap: false,
			events: [],
			checked: {
				membershipConflict: true,
				placeConflicts: [
					{ id: "cnv-design", told: "private" },
					{ id: "cnv-gone", told: "private" },
				],
			},
		});
		release();
		await starting;
		const snapshot = channelsSnapshot(store.getState(), "org-studio");
		expect(snapshot.organizations[0]).toMatchObject({ membershipConflict: true, leftOut: true });
		expect(snapshot.conversations.get("org-studio")?.map((listed) => listed.placeNotice)).toEqual(["told"]);
		store.stop();
	});

	it("does not say again that its record does not hold, from a read asked before the reset", async () => {
		const host = createFakeTeamHost(seed());
		let watched: ((watched: TeamWatched) => void) | undefined;
		const late = held<void>();
		let hold = false;
		const client: TeamClient = {
			...host.client,
			watch: (_organization, onWatched) => {
				watched = onWatched;
				return () => {};
			},
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (!hold || query.read !== "timeline" || !("answer" in answer) || answer.answer !== "messages") return answer;
				hold = false;
				await late.given;
				// Checked before the reset, with the record that did not hold.
				return { ...answer, checked: { memoryBroken: true } };
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const broken = () => channelsSnapshot(store.getState(), "org-studio").organizations[0].memoryBroken;
		hold = true;
		const reading = store.show("org-studio", "cnv-design");
		watched?.({ gap: false, events: [], checked: { memoryBroken: true } });
		expect(broken()).toBeTruthy();
		expect(await channelsActions(store).resetMemory("org-studio")).toEqual({ taken: true });
		late.release();
		await reading;
		expect(broken()).toBeUndefined();
		// Found again after the reset, it is said again.
		watched?.({ gap: false, events: [], checked: { memoryBroken: true } });
		expect(broken()).toBeTruthy();
		store.stop();
	});

	it("deletes nothing in a closed conversation over an edit another window kept", async () => {
		const organizations = seed();
		const [design] = organizations[0].conversations;
		design.conversation = { ...design.conversation, visibility: "private" };
		design.messages = [message(1, "prn-mina")];
		const { client, host, store } = await checking(
			(query) =>
				query.read === "conversations" ? { placeConflicts: [{ id: "cnv-design", told: "open" }] } : undefined,
			organizations,
		);
		await store.show("org-studio", "cnv-design");
		const commands = vi.spyOn(host.client, "command");
		const kept = vi.spyOn(client, "unsent");
		kept.mockResolvedValue([{ change: "edit", conversation: "cnv-design", message: "c-1", seq: 1, body: "kept" }]);
		expect(await channelsActions(store).remove(DESIGN, 1)).toEqual({
			taken: false,
			notice: { reason: "kept_edit_closed" },
		});
		expect(commands).not.toHaveBeenCalled();
		// The window knows of it from now on.
		expect(store.getState().workspaces.get("org-studio")?.unsent).toHaveLength(1);
		kept.mockResolvedValue([]);
		expect(await channelsActions(store).remove(DESIGN, 1)).toEqual({ taken: true });
		store.stop();
	});

	it("knows its person for an owner before the log says who is in, where they created the workspace", async () => {
		const organizations = seed();
		const owns = async (founded: boolean, people = organizations[0].people) => {
			const host = createFakeTeamHost([
				{ ...organizations[0], workspace: { ...organizations[0].workspace, founded }, people },
			]);
			const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
			await store.start();
			const { owner } = channelsSnapshot(store.getState(), "org-studio").organizations[0];
			store.stop();
			return owner;
		};
		expect(await owns(true, [])).toBe(true);
		expect(await owns(false, [])).toBeUndefined();
		// The log's word counts once it is read.
		expect(await owns(true)).toBeUndefined();
		expect(await owns(false, [{ kind: "person", id: "prn-mina", name: "Mina", handle: "mina", role: "owner" }])).toBe(true);
	});

	it("leaves the changes of a closed conversation out when it sends every kept change again", async () => {
		const organizations = seed();
		organizations[0].conversations[0].conversation = {
			...organizations[0].conversations[0].conversation,
			visibility: "private",
		};
		const { client, store } = await checking(
			(query) =>
				query.read === "conversations" ? { placeConflicts: [{ id: "cnv-design", told: "open" }] } : undefined,
			organizations,
		);
		const again = vi.spyOn(client, "tryAllAgain");
		await channelsActions(store).tryAllAgain("org-studio");
		expect(again).toHaveBeenLastCalledWith("org-studio", ["cnv-design"]);
		channelsActions(store).writeAnyway(DESIGN);
		await channelsActions(store).tryAllAgain("org-studio");
		expect(again).toHaveBeenLastCalledWith("org-studio", []);
		store.stop();
	});

	it("says that a conversation is left out, when the app can't show it as it was", async () => {
		let altered = true;
		const { host, store, organization, otherwise } = await checking((query) =>
			altered && query.read === "conversations"
				? { placeConflicts: [{ id: "cnv-gone", told: "private" }] }
				: undefined,
		);
		expect(otherwise()).toEqual([]);
		expect(organization().leftOut).toBe(true);
		// Gone from the list altogether, and no longer told otherwise.
		altered = false;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(organization().leftOut).toBeUndefined());
		store.stop();
	});

	it("says when direct messages hold nothing it can check, and lists again while fewer are left", async () => {
		const host = createFakeTeamHost(seed());
		// How many each list read left unread: the third leaves as many as the
		// second, and the reads stop there.
		const left = [3, 1, 1, 0];
		const lists: number[] = [];
		let unchecked: string[] = ["cnv-hidden"];
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read !== "conversations" || !("answer" in answer) || answer.answer !== "conversations") {
					return answer;
				}
				const unasked = left.shift() ?? 0;
				lists.push(unasked);
				return { ...answer, unchecked, ...(unasked ? { unasked } : {}) };
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const organization = () => channelsSnapshot(store.getState(), "org-studio").organizations[0];
		await vi.waitFor(() => expect(lists).toEqual([3, 1, 1]));
		await new Promise((settle) => setTimeout(settle, 30));
		expect(lists).toEqual([3, 1, 1]);
		expect(organization().unchecked).toBe(true);
		// One that is listed now shows, and is not told of.
		unchecked = ["cnv-design"];
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(organization().unchecked).toBeUndefined());
		store.stop();
	});

	it("lists again after a wait when a list read leaves no fewer unread, or is refused", async () => {
		const host = createFakeTeamHost(seed());
		// What each list read gives: how many it left unread, or a refusal.
		const reads: (number | "refused")[] = [2, 2, "refused", 0];
		const lists: (number | "refused")[] = [];
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read !== "conversations" || !("answer" in answer) || answer.answer !== "conversations") {
					return answer;
				}
				const read = reads.shift() ?? 0;
				lists.push(read);
				if (read === "refused") return { refused: { reason: "busy" } } as TeamRefused;
				return { ...answer, ...(read ? { unasked: read } : {}) };
			},
		};
		const store = createTeamClientStore(client, {
			retryMs: 5,
			busyMs: 1,
			relistMs: 5,
			visibility: windowShown().visibility,
		});
		await store.start();
		await vi.waitFor(() => expect(lists).toEqual([2, 2, "refused", 0]));
		await new Promise((settle) => setTimeout(settle, 30));
		expect(lists).toEqual([2, 2, "refused", 0]);
		store.stop();
	});

	it("lists again when the person opens a direct message the list does not hold", async () => {
		// Mina and Ray's, which Dure does not show yet: opened again, the host
		// names it and tells of nothing new.
		const organizations = seed();
		organizations[0].conversations.push({
			conversation: { id: "cnv-ray", kind: "dm", visibility: "private", lastSeq: 1, parties: ["prn-mina", "prn-ray"] },
			members: ["prn-mina", "prn-ray"],
			messages: [message(1, "prn-ray")],
			lastReadSeq: 0,
			granted: POST,
		});
		const host = createFakeTeamHost(organizations);
		let lists = 0;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read !== "conversations" || !("answer" in answer) || answer.answer !== "conversations") {
					return answer;
				}
				lists += 1;
				return { ...answer, items: answer.items.filter((item) => item.conversation.id !== "cnv-ray") };
			},
		};
		const store = createTeamClientStore(client, {
			retryMs: 5,
			busyMs: 1,
			relistMs: 5,
			visibility: windowShown().visibility,
		});
		await store.start();
		const before = lists;
		await store.send("org-studio", { do: "open_dm", with: "prn-ray", via: "cnv-design" });
		await vi.waitFor(() => expect(lists).toBeGreaterThan(before));
		store.stop();
	});

	it("says it from a page of messages too, though the list says nothing", async () => {
		const { store, otherwise } = await checking((query) =>
			query.read === "timeline" ? { placeConflicts: [{ id: "cnv-design", told: "private" }] } : undefined,
		);
		expect(otherwise()).toEqual([]);
		await store.show("org-studio", "cnv-design");
		expect(otherwise()).toEqual(["told"]);
		store.stop();
	});

	it("says the member log is another one, until the log is read through again", async () => {
		let other = true;
		// Who is in, read again once a page found it, says it too.
		let found = false;
		const { host, store, organization } = await checking((query) => {
			if (!other) return undefined;
			if (query.read === "timeline") found = true;
			return query.read === "timeline" || (found && query.read === "people") ? { membershipConflict: true } : undefined;
		});
		expect(organization().membershipConflict).toBeUndefined();
		await store.show("org-studio", "cnv-design");
		expect(organization().membershipConflict).toBe(true);
		// A later page that needed nothing of the log found nothing to say of
		// it: that clears nothing.
		other = false;
		host.act("org-studio", "prn-ray", {
			do: "post",
			conversation: "cnv-design",
			clientId: "c-3",
			body: "Still here",
			mentions: [],
		});
		await store.show("org-studio", "cnv-design");
		expect(organization().membershipConflict).toBe(true);
		host.admit("org-studio", { kind: "person", id: "prn-zoe", name: "Zoe", handle: "zoe" });
		await vi.waitFor(() => expect(organization().membershipConflict).toBeUndefined());
		store.stop();
	});

	it("reads who is in again when a read first finds another member log, and shows what the host lost", async () => {
		const host = createFakeTeamHost(seed());
		let restoredFromCopy = false;
		let peopleReads = 0;
		const lost = {
			kind: "removal",
			person: { principal: "prn-bo", handle: "bo" },
			by: { principal: "prn-mina", handle: "mina", name: "Mina" },
			action: "remove",
		} as const;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (!restoredFromCopy || !("answer" in answer)) return answer;
				if (answer.answer === "people") {
					peopleReads += 1;
					return {
						...answer,
						checked: { membershipConflict: true },
						restored: { lost: [lost], sending: true },
						outOfDate: true,
					};
				}
				return query.read === "timeline" ? { ...answer, checked: { membershipConflict: true } } : answer;
			},
		};
		const onPeople = vi.fn();
		const store = createTeamClientStore(client, {
			retryMs: 5,
			busyMs: 1,
			visibility: windowShown().visibility,
			onPeople,
		});
		await store.start();
		const organization = () => channelsSnapshot(store.getState(), "org-studio").organizations[0];
		expect(organization().restored).toBeUndefined();
		// Every people answer is told, with what it tells of a restore.
		expect(onPeople).toHaveBeenCalledWith("org-studio", undefined);
		restoredFromCopy = true;
		await store.show("org-studio", "cnv-design");
		await vi.waitFor(() => expect(peopleReads).toBe(1));
		await vi.waitFor(() =>
			expect(organization()).toMatchObject({
				membershipConflict: true,
				restored: { lost: [lost], sending: true },
				peopleOutOfDate: true,
			}),
		);
		expect(onPeople).toHaveBeenLastCalledWith("org-studio", { lost: [lost], sending: true });
		// A later read that finds the same asks nothing more.
		await store.show("org-studio", "cnv-design");
		await new Promise((done) => setTimeout(done, 20));
		expect(peopleReads).toBe(1);
		store.stop();
	});

	it("reads who is in again now and then while it says it gives the host what it lost, and no more once it doesn't", async () => {
		const host = createFakeTeamHost(seed());
		let sending = true;
		let restoredNow = true;
		let peopleReads = 0;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (!("answer" in answer) || answer.answer !== "people") return answer;
				peopleReads += 1;
				return restoredNow
					? { ...answer, restored: { lost: [], cannotTell: true, ...(sending ? { sending: true } : {}) } }
					: answer;
			},
		};
		const store = createTeamClientStore(client, {
			retryMs: 5,
			busyMs: 1,
			sendingMs: 10,
			visibility: windowShown().visibility,
		});
		await store.start();
		const organization = () => channelsSnapshot(store.getState(), "org-studio").organizations[0];
		await vi.waitFor(() => expect(peopleReads).toBeGreaterThanOrEqual(3));
		expect(organization().restored?.sending).toBe(true);
		sending = false;
		await vi.waitFor(() => expect(organization().restored?.sending).toBeUndefined());
		const after = peopleReads;
		await new Promise((done) => setTimeout(done, 60));
		expect(peopleReads).toBe(after);
		expect(organization().restoreEnded).toBeUndefined();
		// The host has it all again: the notice ends, said once.
		restoredNow = false;
		host.admit("org-studio", { kind: "person", id: "prn-zoe", name: "Zoe", handle: "zoe" });
		await vi.waitFor(() => expect(organization().restoreEnded).toBe(true));
		expect(organization().restored).toBeUndefined();
		store.stop();
	});
});

describe("reading the workspaces again", () => {
	const ZOE = { kind: "person", id: "prn-zoe", name: "Zoe", handle: "zoe" } as const;

	it("names someone let in while it watches, once for a batch that tells of it", async () => {
		const { host, store, held } = await started();
		const query = vi.spyOn(host.client, "query");
		host.admit("org-studio", ZOE);
		host.enter("org-studio", "cnv-design", "prn-zoe");
		await vi.waitFor(() => expect(held()?.people.get("prn-zoe")?.name).toBe("Zoe"));
		expect(channelsSnapshot(store.getState(), "org-studio").directory.get("prn-zoe")?.name).toBe("Zoe");
		expect(query.mock.calls.filter(([, asked]) => asked.read === "people")).toHaveLength(1);
	});

	it("reads the people once for a change, whatever else was being read when it came", async () => {
		const host = createFakeTeamHost(seed());
		const slow: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read === "timeline") await new Promise((resume) => setTimeout(resume, 20));
				return answer;
			},
		};
		const query = vi.spyOn(slow, "query");
		const store = createTeamClientStore(slow, { visibility: windowShown().visibility });
		await store.start();
		const shown = store.show("org-studio", "cnv-design");
		query.mockClear();
		host.admit("org-studio", ZOE);
		await shown;
		await new Promise((resume) => setTimeout(resume, 5));
		expect(query.mock.calls.filter(([, asked]) => asked.read === "people")).toHaveLength(1);
	});

	it("names someone let in while its first read of the people was on its way", async () => {
		const host = createFakeTeamHost(seed());
		const answers: (() => void)[] = [];
		const slow: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read === "people") await new Promise<void>((resume) => answers.push(resume));
				return answer;
			},
		};
		const store = createTeamClientStore(slow, { visibility: windowShown().visibility });
		const starting = store.start();
		await vi.waitFor(() => expect(answers).toHaveLength(1));
		host.admit("org-studio", ZOE);
		await vi.waitFor(() => expect(answers).toHaveLength(2));
		// The later one is answered first: the older list is not the last word.
		answers[1]();
		await new Promise((resume) => setTimeout(resume, 5));
		answers[0]();
		await starting;
		expect(store.getState().workspaces.get("org-studio")?.people.get("prn-zoe")?.name).toBe("Zoe");
		expect(answers).toHaveLength(2);
	});

	it("keeps the newer list of people over an older answer that comes after a gap's", async () => {
		const host = createFakeTeamHost(seed());
		let late: (() => void) | undefined;
		const slow: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read === "people" && !late)
					await new Promise<void>((resume) => {
						late = resume;
					});
				return answer;
			},
		};
		const store = createTeamClientStore(slow, { retryMs: 5, visibility: windowShown().visibility });
		const zoe = () => store.getState().workspaces.get("org-studio")?.people.get("prn-zoe");
		const starting = store.start();
		await vi.waitFor(() => expect(late).toBeDefined());
		host.admit("org-studio", ZOE);
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(zoe()).toBeDefined());
		late?.();
		await starting;
		expect(zoe()?.name).toBe("Zoe");
	});

	it("tries the people again by itself where a whole read is under way, and asks for nothing else", async () => {
		const host = createFakeTeamHost(seed());
		const whole = held<void>();
		let holding = false;
		let busy = false;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				if (query.read === "people" && busy) return { refused: { reason: "busy" } };
				const answer = await host.client.query(organization, query);
				if (query.read === "timeline" && holding) await whole.given;
				return answer;
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const workspace = () => store.getState().workspaces.get("org-studio");
		holding = true;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(workspace()?.stale).toBe(true));
		await new Promise((resume) => setTimeout(resume, 10));
		// The whole read has its people already; the change after is refused.
		busy = true;
		host.admit("org-studio", ZOE);
		await new Promise((resume) => setTimeout(resume, 30));
		busy = false;
		whole.release();
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
		await vi.waitFor(() => expect(workspace()?.people.get("prn-zoe")?.name).toBe("Zoe"));
	});

	it("leaves a busy host as long as it asks before it asks for the people again, and asks for nothing more", async () => {
		const host = createFakeTeamHost(seed());
		let asked = 0;
		let busy = false;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				if (!busy) return host.client.query(organization, query);
				asked += 1;
				return { refused: { reason: "busy", retryAfterMs: 60_000 } };
			},
		};
		const store = createTeamClientStore(client, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		busy = true;
		host.admit("org-studio", ZOE);
		await new Promise((resume) => setTimeout(resume, 60));
		expect(asked).toBe(1);
		store.stop();
	});

	/** A store over the seeded host, whose queries `refuse` may answer. */
	const refusing = (retryMs: number) => {
		const host = createFakeTeamHost(seed());
		const asked: string[] = [];
		const turn = { refuse: (_read: string): TeamRefused | undefined => undefined };
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				asked.push(query.read);
				return turn.refuse(query.read) ?? host.client.query(organization, query);
			},
		};
		const store = createTeamClientStore(client, { retryMs, busyMs: 1, visibility: windowShown().visibility });
		return { host, store, asked, turn, workspace: () => store.getState().workspaces.get("org-studio") };
	};
	const AWAY: TeamRefused = { refused: { reason: "unavailable" } };
	const soon = (ms: number) => new Promise((resume) => setTimeout(resume, ms));

	it("reads a workspace it opened without its host as soon as the watch finds the host", async () => {
		// Waits far longer than the test: only the watch's gap can end one.
		const { host, store, turn, workspace } = refusing(60_000);
		turn.refuse = () => AWAY;
		await store.start();
		expect(workspace()?.listed.size).toBe(0);
		turn.refuse = () => undefined;
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(workspace()?.listed.size).toBeGreaterThan(0));
		expect(workspace()?.people.size).toBeGreaterThan(0);
	});

	it("reads everything once more for a gap that came while it read", async () => {
		const { host, store, asked, workspace } = refusing(1);
		await store.start();
		await store.show("org-studio", "cnv-design");
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
		const release = host.holdQueries();
		const people = () => asked.filter((read) => read === "people").length;
		const before = people();
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(people()).toBe(before + 1));
		// What this read asked was asked before the second gap.
		host.restartLog("org-studio");
		release();
		await vi.waitFor(() => expect(people()).toBe(before + 2));
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
	});

	it("leaves a host alone as long as it asked, also when the watch finds it", async () => {
		const { host, store, asked, turn } = refusing(1);
		turn.refuse = () => ({ refused: { reason: "busy", retryAfterMs: 60_000 } });
		await store.start();
		const then = asked.length;
		await soon(30);
		host.restartLog("org-studio");
		await soon(30);
		expect(asked).toHaveLength(then);
		store.stop();
	});

	it("reads once more for what its first read missed only where the watch did not since", async () => {
		const { host, store, asked, turn, workspace } = refusing(1);
		let late: (answer: TeamRefused) => void = () => {};
		const real = host.client.query;
		let first = true;
		host.client.query = async (organization, query) => {
			if (query.read === "granted" && first) {
				first = false;
				return new Promise((resolve) => {
					late = resolve;
				});
			}
			return real(organization, query);
		};
		turn.refuse = () => undefined;
		const starting = store.start();
		await soon(5);
		host.restartLog("org-studio");
		// The gap's own whole read, to its end.
		await vi.waitFor(() => expect(asked.filter((read) => read === "people")).toHaveLength(2));
		await vi.waitFor(() => expect(workspace()?.stale).toBe(false));
		await soon(10);
		const then = asked.filter((read) => read === "people").length;
		late(AWAY);
		await starting;
		await soon(30);
		expect(asked.filter((read) => read === "people")).toHaveLength(then);
	});

	it("names each of two people let in one after the other", async () => {
		const { host, store, workspace } = refusing(5);
		await store.start();
		for (const id of ["zoe", "kai"]) {
			host.admit("org-studio", { ...ZOE, id: `prn-${id}`, name: id });
			await vi.waitFor(() => expect(workspace()?.people.get(`prn-${id}`)?.name).toBe(id));
		}
	});

	it("asks for the people at once for a change told while it waits to try again: the host is there", async () => {
		// Waits far longer than the test.
		const { host, store, asked, turn, workspace } = refusing(60_000);
		await store.start();
		turn.refuse = (read) => (read === "people" ? AWAY : undefined);
		const before = asked.length;
		host.admit("org-studio", { ...ZOE, id: "prn-kai", name: "Kai" });
		await vi.waitFor(() => expect(asked.slice(before)).toContain("people"));
		await soon(5);
		turn.refuse = () => undefined;
		host.admit("org-studio", ZOE);
		await vi.waitFor(() => expect(workspace()?.people.get("prn-zoe")?.name).toBe("Zoe"));
		expect(workspace()?.people.get("prn-kai")?.name).toBe("Kai");
	});

	it("keeps asking for the people for a change that came after it was stopped and started again", async () => {
		const { host, store, turn, workspace } = refusing(40);
		await store.start();
		turn.refuse = (read) => (read === "people" ? AWAY : undefined);
		host.admit("org-studio", { ...ZOE, id: "prn-kai", name: "Kai" });
		await soon(5);
		store.stop();
		turn.refuse = () => undefined;
		await store.start();
		turn.refuse = (read) => (read === "people" ? AWAY : undefined);
		host.admit("org-studio", ZOE);
		await soon(5);
		turn.refuse = () => undefined;
		await vi.waitFor(() => expect(workspace()?.people.get("prn-zoe")?.name).toBe("Zoe"));
	});

	it("takes no answer about the people of a workspace left and joined anew from before", async () => {
		const host = createFakeTeamHost(seed());
		let joined = true;
		const before = held<void>();
		let first = true;
		const client: TeamClient = {
			...host.client,
			workspaces: async () => (joined ? host.client.workspaces() : []),
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read === "people" && first) {
					first = false;
					await before.given;
				}
				return answer;
			},
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		const starting = store.start();
		await soon(5);
		joined = false;
		await store.refresh();
		joined = true;
		host.admit("org-studio", ZOE);
		await store.refresh();
		const zoe = () => store.getState().workspaces.get("org-studio")?.people.get("prn-zoe");
		expect(zoe()).toBeDefined();
		before.release();
		await starting;
		expect(zoe()).toBeDefined();
	});

	it("asks for the people no more once it was stopped", async () => {
		const host = createFakeTeamHost(seed());
		let asked = 0;
		let away = false;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				if (!away) return host.client.query(organization, query);
				asked += 1;
				return { refused: { reason: "unavailable" } };
			},
		};
		const store = createTeamClientStore(client, { retryMs: 1, visibility: windowShown().visibility });
		await store.start();
		away = true;
		host.admit("org-studio", ZOE);
		// Early, while its waits are still short.
		await vi.waitFor(() => expect(asked).toBeGreaterThan(1), { interval: 1 });
		store.stop();
		const then = asked;
		await new Promise((resume) => setTimeout(resume, 150));
		// At most the one under way.
		expect(asked).toBeLessThanOrEqual(then + 1);
	});

	it("asks for the people once more for all the changes that come while it reads them", async () => {
		const host = createFakeTeamHost(seed());
		const first = held<void>();
		let asked = 0;
		let counting = false;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) => {
				const answer = await host.client.query(organization, query);
				if (query.read === "people" && counting) {
					asked += 1;
					if (asked === 1) await first.given;
				}
				return answer;
			},
		};
		const store = createTeamClientStore(client, { visibility: windowShown().visibility });
		await store.start();
		counting = true;
		const people = ["zoe", "kai", "ana", "leo"].map((id) => ({ ...ZOE, id: `prn-${id}`, name: id }));
		for (const person of people) {
			host.admit("org-studio", person);
			await new Promise((resume) => setTimeout(resume, 2));
		}
		expect(asked).toBe(1);
		first.release();
		const named = () => store.getState().workspaces.get("org-studio")?.people;
		await vi.waitFor(() => expect(named()?.get("prn-leo")).toBeDefined());
		expect(asked).toBe(2);
	});

	it("reads a workspace again that it could not read when it opened, also with no gap to say so", async () => {
		const host = createFakeTeamHost(seed());
		let away = true;
		const client: TeamClient = {
			...host.client,
			query: async (organization, query) =>
				away && query.read === "people"
					? { refused: { reason: "unavailable" } }
					: host.client.query(organization, query),
		};
		const store = createTeamClientStore(client, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		const people = () => store.getState().workspaces.get("org-studio")?.people.size;
		expect(people()).toBe(0);
		away = false;
		await vi.waitFor(() => expect(people()).toBeGreaterThan(0));
	});

	it("names someone gone on what they wrote, and lists them nowhere as in", async () => {
		const [studio] = seed();
		const host = createFakeTeamHost([studio]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		host.admit("org-studio", { kind: "person", id: "prn-ray", name: "Ray", handle: "ray", gone: true });
		await vi.waitFor(() => {
			const ray = store.getState().workspaces.get("org-studio")?.people.get("prn-ray");
			expect(ray?.kind === "person" && ray.gone).toBe(true);
		});
		const shown = channelsSnapshot(store.getState(), "org-studio");
		const [written] = shown.messages.get(DESIGN) ?? [];
		expect(shown.directory.get(written.author)?.name).toBe("Ray");
		expect(shown.organizationMembers.get("org-studio")).not.toContain("prn-ray");
		expect(shown.members.get(DESIGN)).toEqual(["prn-mina"]);
		const [flows] = flowsWorkspaces(store.getState().workspaces);
		expect(flows.members.map((member) => member.principal)).toEqual(["prn-mina"]);
	});

	it("tries again until it can name someone let in, where the host was not reached for it", async () => {
		const host = createFakeTeamHost(seed());
		let reachable = true;
		const flaky: TeamClient = {
			...host.client,
			query: (organization, query) =>
				reachable || query.read !== "people"
					? host.client.query(organization, query)
					: Promise.reject(new Error("offline")),
		};
		const store = createTeamClientStore(flaky, { retryMs: 5, visibility: windowShown().visibility });
		await store.start();
		const zoe = () => store.getState().workspaces.get("org-studio")?.people.get("prn-zoe");
		reachable = false;
		host.admit("org-studio", ZOE);
		await new Promise((resume) => setTimeout(resume, 20));
		expect(zoe()).toBeUndefined();
		// Nobody it could name before is lost meanwhile.
		expect(store.getState().workspaces.get("org-studio")?.people.size).toBeGreaterThan(0);
		reachable = true;
		await vi.waitFor(() => expect(zoe()?.name).toBe("Zoe"));
	});

	it("keeps what is held of a workspace still listed, and reads its people again", async () => {
		const host = createFakeTeamHost(seed());
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		const before = store.getState().workspaces.get("org-studio");
		expect(before?.timelines.size).toBeGreaterThan(0);
		await store.refresh("org-studio");
		const after = store.getState().workspaces.get("org-studio");
		// Nothing shown went blank: the conversation's messages stay.
		expect(after?.timelines.get("cnv-design")).toEqual(before?.timelines.get("cnv-design"));
		expect(after?.people.size).toBe(before?.people.size);
		expect(store.getState().read).toBe(true);
	});
});

describe("what a change names", () => {
	it("names the message the view shows, a reply's thread, and a reply's root", async () => {
		const host = createFakeTeamHost(seed());
		const sent: unknown[] = [];
		const recording: TeamClient = {
			...host.client,
			command: async (organization, command) => {
				sent.push(command);
				return host.client.command(organization, command);
			},
		};
		const store = createTeamClientStore(recording, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		await store.show("org-studio", "cnv-design", 1);
		const actions = channelsActions(store);
		await actions.edit(DESIGN, 2, "now");
		await actions.post(DESIGN, { body: "re", mentions: [], files: [] }, 1);
		await actions.post(DESIGN, { body: "top", mentions: [], files: [] });
		expect(sent[0]).toMatchObject({
			do: "edit",
			seq: 2,
			target: { author: "prn-ray", clientId: "c-2" },
			thread: 1,
		});
		expect(sent[1]).toMatchObject({ do: "post", thread: 1, target: { author: "prn-ray", clientId: "c-1" } });
		expect(sent[2]).not.toHaveProperty("target");
		// One the view does not show is not sent at all.
		expect(await actions.remove(DESIGN, 99)).toEqual({ taken: false, notice: { reason: "unknown_message" } });
		expect(sent).toHaveLength(3);
	});

	it("takes down the message the view shows, by its author and client id, in its thread", async () => {
		const host = createFakeTeamHost(seed());
		const taken: unknown[] = [];
		const recording: TeamClient = {
			...host.client,
			takeDown: async (organization, message) => {
				taken.push([organization, message]);
				return host.client.takeDown(organization, message);
			},
		};
		const store = createTeamClientStore(recording, { visibility: windowShown().visibility });
		await store.start();
		await store.show("org-studio", "cnv-design");
		await store.show("org-studio", "cnv-design", 1);
		const actions = channelsActions(store);
		expect(await actions.takeDown(DESIGN, 2)).toEqual({ taken: true });
		expect(taken).toEqual([
			[
				"org-studio",
				{ conversation: "cnv-design", seq: 2, thread: 1, target: { author: "prn-ray", clientId: "c-2" } },
			],
		]);
		// One the view does not show is not sent at all.
		expect(await actions.takeDown(DESIGN, 99)).toEqual({
			taken: false,
			notice: { reason: "unknown_message" },
		});
		expect(taken).toHaveLength(1);
	});
});

});

describe("signing again what a host that went back lost", () => {
	it("asks the device client, reads the workspace again after, and says what came of it", async () => {
		const host = createFakeTeamHost(seed());
		let answer: { signed: number; moved?: true } | TeamRefused = { signed: 2, moved: true };
		const signAgain = vi.fn(async () => answer);
		const client: TeamClient = { ...host.client, signAgain };
		const store = createTeamClientStore(client, { retryMs: 5, busyMs: 1, visibility: windowShown().visibility });
		await store.start();
		const refresh = vi.spyOn(store, "refresh");
		const actions = channelsActions(store, client);
		expect(await actions.signAgain("org-studio")).toEqual({ taken: true, signed: 2, moved: true });
		expect(signAgain).toHaveBeenCalledWith("org-studio");
		expect(refresh).toHaveBeenCalledWith("org-studio");
		answer = { refused: { reason: "presence.cancelled" } };
		expect(await actions.signAgain("org-studio")).toEqual({
			taken: false,
			notice: { reason: "presence.cancelled" },
		});
		// Without a device client nothing is signed.
		expect(await channelsActions(store).signAgain("org-studio")).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
		});
		store.stop();
	});
});

describe("reading the messages before the first one held", () => {
	it("reads a page for a conversation one read at a time, and says whether any message came", async () => {
		const { host, store, held } = await started();
		// With the seed's first message, 61 at the top level: a page and eleven.
		for (let sent = 0; sent < 60; sent += 1) {
			host.act("org-studio", "prn-ray", {
				do: "post",
				conversation: "cnv-design",
				body: `more ${sent}`,
				mentions: [],
				clientId: `more-${sent}`,
			});
		}
		await store.show("org-studio", "cnv-design");
		const first = () => held()?.timelines.get("cnv-design")?.messages[0]?.seq;
		const earlier = () => channelsSnapshot(store.getState(), "org-studio").earlier?.has(DESIGN);
		expect([first(), earlier()]).toEqual([13, true]);

		const actions = channelsActions(store);
		const query = vi.spyOn(host.client, "query");
		// Asked twice at once, the page is read once and answers both.
		const both = await Promise.all([actions.showEarlier(DESIGN), actions.showEarlier(DESIGN)]);
		expect(both).toEqual([
			{ taken: true, came: true },
			{ taken: true, came: true },
		]);
		expect(query).toHaveBeenCalledTimes(1);
		expect(query).toHaveBeenLastCalledWith(
			"org-studio",
			expect.objectContaining({ read: "timeline", conversation: "cnv-design", range: { before: 13 } }),
		);
		expect([first(), earlier()]).toEqual([1, false]);
		expect(held()?.timelines.get("cnv-design")?.messages).toHaveLength(61);

		// Before the first message of all there is none.
		expect(await actions.showEarlier(DESIGN)).toEqual({ taken: true, came: false });
		// A host that gives no page says why, and the next read asks again.
		query.mockResolvedValueOnce({ refused: { reason: "unavailable" } });
		expect(await actions.showEarlier(DESIGN)).toEqual({ taken: false, notice: { reason: "unavailable" } });
		expect(await actions.showEarlier(DESIGN)).toEqual({ taken: true, came: false });
		// A conversation that holds no message has none to read before.
		const reads = query.mock.calls.length;
		expect(await actions.showEarlier(conversationKey("org-studio", "cnv-none"))).toEqual({ taken: true, came: false });
		expect(query).toHaveBeenCalledTimes(reads);
		store.stop();
	});

	it("keeps an on-screen conversation and thread retained and refreshed while 30 others open and close", async () => {
		const base = seed()[0];
		const conversations = [
			{
				conversation: { id: "cnv-pinned", kind: "channel" as const, visibility: "open" as const, name: "pinned", lastSeq: 31 },
				members: ["prn-mina", "prn-ray"],
				messages: Array.from({ length: 31 }, (_, i) => ({
					...message(i + 1, "prn-ray", { conversation: "cnv-pinned", id: `pin-${i + 1}`, body: `root ${i + 1}`, replies: 1 }),
				})),
				lastReadSeq: 31,
				granted: POST,
			},
			...Array.from({ length: 30 }, (_, i) => ({
				conversation: { id: `cnv-extra-${i}`, kind: "channel" as const, visibility: "open" as const, name: `extra-${i}`, lastSeq: 1 },
				members: ["prn-mina", "prn-ray"],
				messages: [{ ...message(1, "prn-ray", { conversation: `cnv-extra-${i}`, id: `ex-${i}-1`, body: `hello ${i}` }) }],
				lastReadSeq: 1,
				granted: POST,
			})),
		];
		const host = createFakeTeamHost([{ ...base, conversations }]);
		const store = createTeamClientStore(host.client, { visibility: windowShown().visibility });
		await store.start();
		const held = () => store.getState().workspaces.get("org-studio");

		// Keep cnv-pinned and its thread root 1 on screen (not released).
		const releasePinned = await store.show("org-studio", "cnv-pinned");
		const releasePinnedThread = await store.show("org-studio", "cnv-pinned", 1);

		// Open and close 30 other conversations and 30 other threads.
		for (let i = 0; i < 30; i += 1) {
			const releaseConv = await store.show("org-studio", `cnv-extra-${i}`);
			releaseConv();
			const releaseThread = await store.show("org-studio", "cnv-pinned", i + 2);
			releaseThread();
		}

		// The on-screen conversation and thread were never evicted; only the
		// oldest 6 released items past the 24 cap were dropped.
		expect(held()?.timelines.has("cnv-pinned")).toBe(true);
		expect(held()?.timelines.has("cnv-extra-0")).toBe(false);
		expect(held()?.timelines.has("cnv-extra-5")).toBe(false);
		expect(held()?.timelines.has("cnv-extra-6")).toBe(true);
		expect(held()?.timelines.has("cnv-extra-29")).toBe(true);

		expect(held()?.threads.has("cnv-pinned\u00001")).toBe(true);
		expect(held()?.threads.has("cnv-pinned\u00002")).toBe(false);
		expect(held()?.threads.has("cnv-pinned\u00007")).toBe(false);
		expect(held()?.threads.has("cnv-pinned\u00008")).toBe(true);
		expect(held()?.threads.has("cnv-pinned\u000031")).toBe(true);

		// After a watch gap, the still-shown conversation and thread are refreshed.
		host.act("org-studio", "prn-ray", {
			do: "post",
			conversation: "cnv-pinned",
			body: "fresh on pinned",
			mentions: [],
			clientId: "fresh-pin",
		});
		host.act("org-studio", "prn-ray", {
			do: "post",
			conversation: "cnv-pinned",
			thread: 1,
			body: "fresh on thread 1",
			mentions: [],
			clientId: "fresh-thread-1",
		});
		host.restartLog("org-studio");
		await vi.waitFor(() => expect(held()?.stale).toBe(false));
		expect(held()?.timelines.get("cnv-pinned")?.messages.map((m) => m.body)).toContain("fresh on pinned");
		expect(held()?.threads.get("cnv-pinned\u00001")?.messages.map((m) => m.body)).toContain("fresh on thread 1");

		releasePinnedThread();
		releasePinned();
		store.stop();
	});
});
