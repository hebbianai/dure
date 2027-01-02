import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => {
	const channels: { onmessage?: (value: unknown) => void }[] = [];
	return {
		invoke: vi.fn(),
		listen: vi.fn(),
		channels,
		Channel: class {
			onmessage?: (value: unknown) => void;
			constructor() {
				channels.push(this);
			}
		},
	};
});
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: mocks.Channel }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));

import { createTauriTeamClient, hubTeamTrialWorkspaces, onTeamChatTurned } from "@/lib/ipc/teamClient";

const MESSAGE = {
	id: "msg-1",
	conversation: "cnv-1",
	seq: 1,
	author: "prn-ray",
	body: "hi",
	mentions: [],
	clientId: "c-1",
	createdAtMs: 1,
	replies: 0,
	shownAs: "signed",
};

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.channels.length = 0;
});
afterEach(() => vi.useRealTimers());

describe("the TeamClient over the device client", () => {
	it("asks only for the trial workspace list and returns one name per workspace", async () => {
		const named = { organizationId: "org-pier", name: "Pier" };
		const unnamed = { organizationId: "org-bay", name: null };
		mocks.invoke.mockResolvedValueOnce([
			null, { name: "Unknown" }, { organizationId: "", name: "Invalid" },
			{ ...named, name: null }, named, unnamed, named,
		]);
		expect(await hubTeamTrialWorkspaces()).toEqual([named, unnamed]);
		expect(mocks.invoke.mock.calls).toEqual([["hub_team_trial_workspaces"]]);
	});

	it("shows no trial workspaces when the command is refused or the reply is malformed", async () => {
		mocks.invoke.mockRejectedValueOnce(new Error("refused"));
		expect(await hubTeamTrialWorkspaces()).toEqual([]);
		mocks.invoke.mockResolvedValueOnce("invalid");
		expect(await hubTeamTrialWorkspaces()).toEqual([]);
	});

	it("lists the workspaces the device keeps, by the name its record keeps, with whether the system prompts and it manages", async () => {
		mocks.invoke.mockResolvedValueOnce([
			{ id: "org-1", name: "Harbor", principal: "prn-mina", noticed: 0, untoldUses: 0, prompts: true, manages: true, founded: true },
			{ id: "org-2", name: "", principal: "prn-mina", noticed: 0, untoldUses: 0, prompts: false, manages: false, founded: false },
			{ principal: "no id" },
		]);
		expect(await createTauriTeamClient().workspaces()).toEqual([
			{ id: "org-1", name: "Harbor", principal: "prn-mina", prompts: true, manages: true, founded: true },
			// No name to show: the host's hello names it.
			{ id: "org-2", principal: "prn-mina", prompts: false, manages: false, founded: false },
		]);
		expect(mocks.invoke).toHaveBeenCalledWith("plugin:team|workspaces", undefined);
	});

	it("reads a page as the device client checked it, and people from the log it followed", async () => {
		const client = createTauriTeamClient();
		mocks.invoke.mockResolvedValueOnce({
			read: { answer: "messages", with: { messages: [MESSAGE], more: true, dropped: 1, place: {} } },
			keyUse: "own",
		});
		const query = { read: "timeline", conversation: "cnv-1", range: "latest", limit: 50 } as const;
		expect(await client.query("org-1", query)).toMatchObject({
			answer: "messages",
			messages: [{ id: "msg-1", shownAs: "signed" }],
			more: true,
			checked: { dropped: 1 },
		});
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|query", { organization: "org-1", query });

		mocks.invoke.mockResolvedValueOnce({ people: [{ principal: "prn-ray", name: "Ray", handle: "ray", role: "organization.member" }] });
		expect(await client.query("org-1", { read: "people" })).toEqual({
			answer: "people",
			people: [{ kind: "person", id: "prn-ray", name: "Ray", handle: "ray", role: "member" }],
		});
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|people", { organization: "org-1" });
	});

	it("asks the host who is in a conversation, as the core's read", async () => {
		const client = createTauriTeamClient();
		mocks.invoke.mockResolvedValueOnce({
			read: {
				answer: "channel_members",
				with: { members: [{ principal: "prn-ray", roles: ["conversation.member"] }], next: "prn-ray" },
			},
			keyUse: "own",
		});
		const query = { read: "channel_members", conversation: "cnv-1", limit: 50 } as const;
		expect(await client.query("org-1", query)).toEqual({
			answer: "channel_members",
			members: ["prn-ray"],
			next: "prn-ray",
		});
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|query", { organization: "org-1", query });
	});

	it("takes a message down by the one the view shows, in its thread", async () => {
		mocks.invoke.mockResolvedValueOnce({ reply: { reply: "done" }, keyUse: "own" });
		const target = { author: "prn-ray", clientId: "c-2" };
		expect(
			await createTauriTeamClient().takeDown("org-1", { conversation: "cnv-1", seq: 2, thread: 1, target }),
		).toEqual({ reply: "done" });
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|take_down", {
			organization: "org-1",
			conversation: "cnv-1",
			seq: 2,
			thread: 1,
			target,
		});
	});

	it("sends a change with the message it names apart from the core's command", async () => {
		mocks.invoke.mockResolvedValueOnce({ reply: { reply: "done" }, keyUse: "own" });
		const client = createTauriTeamClient();
		const target = { author: "prn-mina", clientId: "c-4" };
		expect(
			await client.command("org-1", { do: "edit", conversation: "cnv-1", seq: 4, body: "now", target, thread: 2 }),
		).toEqual({ reply: "done" });
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|command", {
			organization: "org-1",
			command: { do: "edit", conversation: "cnv-1", seq: 4, body: "now" },
			target,
			thread: 2,
		});
		// A reply's thread is the core's own; only its root is apart.
		mocks.invoke.mockRejectedValueOnce({ code: "team_refused", refusal: { refused: "denied" } });
		expect(
			await client.command("org-1", {
				do: "post",
				conversation: "cnv-1",
				thread: 2,
				body: "re",
				mentions: [],
				clientId: "c-5",
				target,
			}),
		).toEqual({ refused: { reason: "denied" } });
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|command", {
			organization: "org-1",
			command: { do: "post", conversation: "cnv-1", thread: 2, body: "re", mentions: [], clientId: "c-5" },
			target,
		});
	});

	it("watches with this page's generation, reads again after a watch ended, and stops by its token", async () => {
		vi.useFakeTimers();
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "transcript_follow_page") return 7;
			if (command === "plugin:team|watch") return 41 + mocks.channels.length;
			return undefined;
		});
		const told: unknown[] = [];
		const stop = createTauriTeamClient().watch("org-1", (watched) => told.push(watched));
		await vi.waitFor(() => expect(mocks.channels).toHaveLength(1));
		await vi.waitFor(() =>
			expect(mocks.invoke).toHaveBeenCalledWith("plugin:team|watch", {
				organization: "org-1",
				generation: 7,
				onNews: mocks.channels[0],
			}),
		);
		mocks.channels[0].onmessage?.({ news: "watched", gap: false, events: [{ ...MESSAGE, event: "posted" }], more: false, dropped: 0 });
		mocks.channels[0].onmessage?.({ news: "key_use", keyUse: "elsewhere" });
		mocks.channels[0].onmessage?.({ news: "ended", code: "team_unreachable" });
		expect(told).toEqual([
			{ gap: false, events: [{ event: "posted", message: expect.objectContaining({ id: "msg-1" }) }] },
			{ gap: true, events: [] },
		]);
		// Watched anew a second later, with the generation asked only once.
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() =>
			expect(mocks.invoke.mock.calls.filter(([command]) => command === "plugin:team|watch")).toHaveLength(2),
		);
		expect(mocks.invoke.mock.calls.filter(([command]) => command === "transcript_follow_page")).toHaveLength(1);
		stop();
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|watch_stop", { organization: "org-1", token: 43 });
	});

	it("watches no more once removed, backs off a watch it is refused, and leaves none pending once stopped", async () => {
		vi.useFakeTimers();
		let refuse = true;
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "transcript_follow_page") return 7;
			if (command === "plugin:team|watch") {
				if (refuse) throw { code: "team_busy" };
				return 50;
			}
			return undefined;
		});
		const watches = () => mocks.invoke.mock.calls.filter(([command]) => command === "plugin:team|watch").length;
		const client = createTauriTeamClient();
		const stop = client.watch("org-1", () => {});
		await vi.waitFor(() => expect(watches()).toBe(1));
		// Refused: tried again after one second, then after two.
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(watches()).toBe(2));
		await vi.advanceTimersByTimeAsync(1_000);
		expect(watches()).toBe(2);
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(watches()).toBe(3));
		// Stopped with a try pending: none comes.
		stop();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(watches()).toBe(3);

		// Removed: told so, and no watch after it.
		refuse = false;
		const told: unknown[] = [];
		const removed = client.watch("org-2", (watched) => told.push(watched));
		await vi.waitFor(() => expect(watches()).toBe(4));
		mocks.channels[mocks.channels.length - 1].onmessage?.({ news: "ended", code: "team_removed" });
		expect(told).toEqual([{ gap: true, events: [], removed: true }]);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(watches()).toBe(4);
		removed();

		// Left by this device, as another window learns it: gone as when
		// removed, and no watch after it.
		const toldLeft: unknown[] = [];
		const left = client.watch("org-3", (watched) => toldLeft.push(watched));
		await vi.waitFor(() => expect(watches()).toBe(5));
		mocks.channels[mocks.channels.length - 1].onmessage?.({ news: "ended", code: "team_left" });
		expect(toldLeft).toEqual([{ gap: true, events: [], removed: true }]);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(watches()).toBe(5);
		left();
	});

	it("reads again once its news is back after it ended: what came meanwhile went to other windows alone", async () => {
		vi.useFakeTimers();
		let token = 40;
		// As the device client does where another window watches already: the
		// page joins that watch, and is told what comes from then on.
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "transcript_follow_page") return 7;
			if (command === "plugin:team|watch") {
				token += 1;
				return token;
			}
			return undefined;
		});
		const told: unknown[] = [];
		const stop = createTauriTeamClient().watch("org-1", (watched) => told.push(watched));
		await vi.waitFor(() => expect(token).toBe(41));
		// The window reads everything as it opens: nothing is told for that.
		expect(told).toEqual([]);
		const gap = { gap: true, events: [] };
		mocks.channels[0].onmessage?.({ news: "ended", code: "team_refused" });
		expect(told).toEqual([gap]);
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(token).toBe(42));
		expect(told).toEqual([gap, gap]);
		// And is told no more than that by itself.
		await vi.advanceTimersByTimeAsync(60_000);
		expect(told).toEqual([gap, gap]);
		stop();
	});

	it("tells nothing of a watch that came back after it was stopped", async () => {
		vi.useFakeTimers();
		let back: (token: number) => void = () => {};
		let watches = 0;
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "transcript_follow_page") return 7;
			if (command !== "plugin:team|watch") return undefined;
			watches += 1;
			return watches === 1 ? 41 : new Promise<number>((resolve) => (back = resolve));
		});
		const told: unknown[] = [];
		const stop = createTauriTeamClient().watch("org-1", (watched) => told.push(watched));
		await vi.waitFor(() => expect(watches).toBe(1));
		mocks.channels[0].onmessage?.({ news: "ended", code: "team_refused" });
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(watches).toBe(2));
		stop();
		back(42);
		await vi.advanceTimersByTimeAsync(0);
		expect(told).toHaveLength(1);
	});

	it("tries a start that both ended on its channel and was refused again once", async () => {
		vi.useFakeTimers();
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "transcript_follow_page") return 7;
			if (command === "plugin:team|watch") {
				// As the bridge does for a workspace it no longer holds.
				mocks.channels[mocks.channels.length - 1].onmessage?.({ news: "ended", code: "team_unavailable" });
				throw { code: "team_unavailable" };
			}
			return undefined;
		});
		const watches = () => mocks.invoke.mock.calls.filter(([command]) => command === "plugin:team|watch").length;
		const stop = createTauriTeamClient().watch("org-1", () => {});
		await vi.waitFor(() => expect(watches()).toBe(1));
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(watches()).toBe(2));
		// One try waiting, not two: the next comes two seconds on, alone.
		await vi.advanceTimersByTimeAsync(1_000);
		expect(watches()).toBe(2);
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(watches()).toBe(3));
		stop();
	});

	it("sends a plain post with nothing apart from it", async () => {
		mocks.invoke.mockResolvedValueOnce({ reply: { reply: "posted", seq: 3 }, keyUse: "own" });
		await createTauriTeamClient().command("org-1", {
			do: "post",
			conversation: "cnv-1",
			body: "hi",
			mentions: [],
			clientId: "c-3",
		});
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|command", {
			organization: "org-1",
			command: { do: "post", conversation: "cnv-1", body: "hi", mentions: [], clientId: "c-3" },
		});
	});
});

describe("the news that team chat's switch was turned", () => {
	it("says whether it is off now, and nothing of one it can't read", async () => {
		const heard = vi.fn();
		await onTeamChatTurned(heard);
		const [event, tell] = mocks.listen.mock.calls[0];
		expect(event).toBe("hub://team-switch");
		for (const payload of [{ offered: true, on: false }, { offered: true, on: true }, null, { offered: true }])
			tell({ payload });
		expect(heard.mock.calls.map(([news]) => news.off)).toEqual([true, false, false, false]);
	});
});
