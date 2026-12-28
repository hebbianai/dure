import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

import { forgetKept, giveKept, keptFor, keptValues } from "@/lib/ipc/keptValues";
import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { createSecretActions } from "@/lib/team/client/secretActions";
import { conversationKey } from "@/lib/team/teamModel";

const MARKER = "mk-4625-a1b2c3d4e5";
const ENTRY = "a".repeat(32);
const key = conversationKey("org", "dm");
const actions = createSecretActions(secretCalls, "sendFirstUntil", { list: keptFor, give: giveKept });

beforeEach(() => mocks.invoke.mockReset());

describe("kept passwords and keys (#4625)", () => {
	it("lists what is kept by label, and refuses an entry that doesn't read", async () => {
		const entry = { id: ENTRY, label: "Release token", project: "/work/site/.git", keptAtMs: 1, lastGiven: { atMs: 5, agent: "release-fix" } };
		mocks.invoke.mockResolvedValue({ project: "/work/site/.git", values: [entry, { id: 1 }] });
		const { keptAtMs: _, ...read } = entry;
		expect(await actions.kept?.(key, { seq: 3 })).toEqual({ taken: true, project: "/work/site/.git", values: [read] });
		expect(mocks.invoke).toHaveBeenLastCalledWith("kept_values", { request: { do: "list", target: { conversation: "dm", seq: 3 } } });
	});

	it("tells a store that can't be read from an agent with no project", async () => {
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "kept_store" });
		expect(await keptFor({})).toEqual({ taken: false, notice: { reason: "hosting.kept_store" } });
		mocks.invoke.mockRejectedValueOnce({ code: "team_unreachable" });
		expect(await keptFor({})).toBeUndefined();
		mocks.invoke.mockResolvedValueOnce({ values: null });
		expect(await keptFor({})).toBeUndefined();
	});

	it("gives a kept value by its entry alone, and a plain one the way it always went", async () => {
		mocks.invoke.mockResolvedValue({ given: { seq: 3 } });
		expect(await actions.give(key, 3, { project: "p", entry: ENTRY }, 900)).toEqual({ taken: true });
		expect(mocks.invoke).toHaveBeenLastCalledWith("kept_value_give", {
			body: { schemaVersion: 1, give: { conversation: "dm", seq: 3, deadlineMs: 900 } }, shown: "p", entry: ENTRY,
		});
		await actions.give(key, 3, MARKER);
		expect(mocks.invoke.mock.lastCall?.[0]).toBe("hub_personal");
		const plain = createSecretActions(secretCalls, "sendFirstUntil");
		expect(plain.kept).toBeUndefined();
		mocks.invoke.mockClear();
		expect((await plain.give(key, 3, { project: "p", entry: ENTRY })).taken).toBe(false);
		expect(mocks.invoke).not.toHaveBeenCalled();
	});

	it("says that a value was given when it could not be kept", async () => {
		mocks.invoke.mockResolvedValue({ given: { seq: 3 }, notKept: "kept_long" });
		expect(await actions.give(key, 3, { project: "p", value: MARKER, keep: "Release token" })).toEqual({
			taken: true, notice: { reason: "not_kept.kept_long" },
		});
		expect(mocks.invoke.mock.lastCall?.[1]).toMatchObject({ shown: "p", keep: "Release token", body: { give: { value: MARKER } } });
	});

	it("counts a removal it can't read as one that is left", async () => {
		mocks.invoke.mockResolvedValueOnce({ removed: 1, left: 0 });
		expect(await forgetKept(ENTRY)).toEqual({ taken: true, left: 0 });
		mocks.invoke.mockResolvedValueOnce({});
		expect(await forgetKept(ENTRY)).toEqual({ taken: true, left: 1 });
		mocks.invoke.mockResolvedValueOnce({ values: [{ id: ENTRY, label: "x", project: "p", removing: true }] });
		expect(await keptValues()).toMatchObject({ values: [{ removing: true }] });
	});
});
