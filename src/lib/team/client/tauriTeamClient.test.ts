import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => {
	const channels: { onmessage?: (value: unknown) => void }[] = [];
	return {
		invoke: vi.fn(),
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

import { createTauriTeamClient } from "@/lib/team/client/tauriTeamClient";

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
	it("lists the workspaces the device keeps, with whether the system prompts", async () => {
		mocks.invoke.mockResolvedValueOnce([
			{ id: "org-1", principal: "prn-mina", noticed: 0, untoldUses: 0, prompts: true },
			{ principal: "no id" },
		]);
		expect(await createTauriTeamClient().workspaces()).toEqual([
			{ id: "org-1", principal: "prn-mina", prompts: true },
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

		mocks.invoke.mockResolvedValueOnce([{ principal: "prn-ray", name: "Ray", handle: "ray", role: "organization.member" }]);
		expect(await client.query("org-1", { read: "people" })).toEqual({
			answer: "people",
			people: [{ kind: "person", id: "prn-ray", name: "Ray", handle: "ray" }],
		});
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|people", { organization: "org-1" });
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
		await vi.waitFor(() =>
			expect(mocks.invoke).toHaveBeenCalledWith(
				"plugin:team|watch",
				expect.objectContaining({ organization: "org-1", generation: 7 }),
			),
		);
		mocks.channels[0].onmessage?.({ news: "watched", gap: false, events: [{ ...MESSAGE, event: "posted" }], more: false, dropped: 0 });
		mocks.channels[0].onmessage?.({ news: "key_use", keyUse: "elsewhere" });
		mocks.channels[0].onmessage?.({ news: "ended", code: "team_unreachable" });
		expect(told).toEqual([
			{ gap: false, events: [{ event: "posted", message: expect.objectContaining({ id: "msg-1" }) }] },
			{ gap: true, events: [] },
		]);
		// Watched anew a second later.
		await vi.advanceTimersByTimeAsync(1_000);
		await vi.waitFor(() => expect(mocks.channels).toHaveLength(2));
		await vi.waitFor(() =>
			expect(mocks.invoke.mock.calls.filter(([command]) => command === "plugin:team|watch")).toHaveLength(2),
		);
		stop();
		expect(mocks.invoke).toHaveBeenLastCalledWith("plugin:team|watch_stop", { organization: "org-1", token: 43 });
	});
});
