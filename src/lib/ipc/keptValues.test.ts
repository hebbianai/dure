import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

import { forgetKept, forgetKeptOfServer, giveKept, keptFor, keptValues } from "@/lib/ipc/keptValues";
import { secretCalls, serverOffers, serverOnce } from "@/lib/ipc/personalWorkspace";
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

	it("forgets by login alone, without passing host credentials or requiring a live profile", async () => {
		const host = { host: "build.example", port: 2222, user: "release", password: MARKER };
		mocks.invoke.mockResolvedValue({ removed: 2, left: 1 });
		expect(await forgetKeptOfServer(host)).toMatchObject({ taken: true, left: 1 });
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("kept_values", {
			request: { do: "forgetServer", server: { host: host.host, port: host.port, login: host.user } },
		});
	});

	it("detects a removed profile while local deletion awaits remote confirmation", async () => {
		mocks.invoke.mockResolvedValueOnce({ values: [{ id: ENTRY, label: "Release", project: "/srv/atlas",
			host: "stage", login: "deploy", port: 22, computer: "deploy@stage:22", profile: "staging",
			removing: true, localDeleted: true, pendingUntilMs: 9000 }] })
			.mockResolvedValueOnce({ schemaVersion: 1, profiles: [] });
		expect(await keptValues()).toMatchObject({ values: [{ profileGone: true, localDeleted: true, pendingUntilMs: 9000 }] });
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

describe("keeping a value for a checked server project", () => {
	const project = "/srv/atlas";
	const computer = "deploy@stage:22";
	const target = { conversation: "dm", agentId: "writer" };
	const card = { conversation: "dm", seq: 7, message: "m7", agent: "writer", name: "KEY", label: "Release", folder: "/tmp", command: "publish" };
	const entry = { project, computer, id: ENTRY, label: "Release" };
	const preview = { login: "deploy", host: "stage", port: 22, schemaVersion: 1, ready: true, nowMs: 1_000, agent: "Writer", binding: "bound", project, computer,
		kept: { project, computer, values: [entry] }, cards: [] };

	it("answers a request using only the displayed reference, and never the command's folder", async () => {
		const once = serverOnce("stage", () => project);
		mocks.invoke.mockResolvedValue(preview);
		const reply = await once(card, { inspect: {} });
		expect(reply.server).toMatchObject({ project, computer, kept: { values: [entry] } });
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("hub_personal", {
			backend: { profile: "stage" }, operation: "secret", body: { card, action: { inspect: {} }, project },
		});
		const give = { latestStartMs: 10, submissionId: "once" };
		await once(card, { give: { ...give, value: { project, entry: ENTRY } } }, reply.binding);
		expect(mocks.invoke).toHaveBeenLastCalledWith("hub_personal", {
			backend: { profile: "stage" }, operation: "secret",
			body: { card, action: { give }, binding: "bound", choice: { shown: project, entry: ENTRY } },
		});
		await once(card, { give: { ...give, value: { project, keep: "New", value: MARKER } } }, reply.binding);
		expect(mocks.invoke.mock.lastCall?.[1].body).toEqual({
			card, action: { give: { ...give, value: MARKER } }, binding: "bound", choice: { shown: project, keep: "New" },
		});
	});

	it("keeps typed Once without a matching project and never chooses from a partial list", async () => {
		mocks.invoke.mockResolvedValue(preview);
		expect((await serverOnce("stage", () => "/tmp")(card, { inspect: {} })).server).toBeUndefined();
		mocks.invoke.mockResolvedValue({ ...preview, kept: { ...preview.kept, values: [entry, { id: 2 }] } });
		expect((await serverOnce("stage", () => project)(card, { inspect: {} })).server?.kept).toBeUndefined();
		mocks.invoke.mockResolvedValue({ ...preview, kept: { ...preview.kept, values: [{ ...entry, computer: "elsewhere" }] } });
		expect((await serverOnce("stage", () => project)(card, { inspect: {} })).server?.kept).toBeUndefined();
		const before = mocks.invoke.mock.calls.length;
		await expect(serverOnce("stage", () => "/tmp")(card, { give: {
			value: { project, entry: ENTRY }, latestStartMs: 10, submissionId: "once",
		} }, "bound")).rejects.toMatchObject({ because: "kept_moved" });
		expect(mocks.invoke.mock.calls).toHaveLength(before);
	});

	it("finds a delayed server offer by submission across openings without sending the value again", async () => {
		const open = () => serverOffers("delayed", () => project).offer!(key, "writer");
		mocks.invoke.mockResolvedValueOnce(preview).mockRejectedValueOnce({ code: "team_unreachable" })
			.mockResolvedValueOnce({ seq: null, nowMs: 2_000 });
		const ready = await open();
		if (!ready.taken) throw new Error("expected preview");
		expect(await ready.give("Publish", MARKER, 90_000)).toMatchObject({
			taken: false, notice: { reason: "secret.unknown", untilMs: 90_000 },
		});
		const { submissionId } = mocks.invoke.mock.calls[1][1].body;
		const read = { schemaVersion: 1, checkOffer: { target, submissionId }, project, binding: "bound" };
		expect(mocks.invoke.mock.lastCall?.[1].body).toEqual(read);
		mocks.invoke.mockResolvedValueOnce({ seq: 8, nowMs: 3_000 });
		expect(await open()).toMatchObject({ taken: false, notice: { card: { conversation: key, seq: 8 } } });
		expect(mocks.invoke.mock.lastCall?.[1].body).toEqual(read);
		expect(mocks.invoke).toHaveBeenCalledTimes(4);
	});

	it("reuses a missing offer's submission only after the cutoff and another explicit give", async () => {
		const open = () => serverOffers("retry", () => project).offer!(key, "writer");
		const offline = { code: "team_unreachable" };
		mocks.invoke.mockResolvedValueOnce(preview).mockRejectedValueOnce(offline)
			.mockRejectedValueOnce(offline).mockRejectedValueOnce(offline);
		const first = await open();
		if (!first.taken) throw new Error("expected preview");
		await first.give("Publish", { entry: ENTRY, project });
		const { latestStartMs, submissionId } = mocks.invoke.mock.calls[1][1].body;
		expect(await open()).toEqual({ taken: false, notice: { reason: "secret.unknown", untilMs: latestStartMs + 3_600_000 } });
		const nowMs = latestStartMs + 1;
		mocks.invoke.mockResolvedValueOnce({ seq: null, nowMs }).mockResolvedValueOnce({ ...preview, nowMs });
		const second = await open();
		if (!second.taken) throw new Error("expected second preview");
		expect(mocks.invoke.mock.calls.filter(([, request]) => request.body.sendFirst)).toHaveLength(1);
		mocks.invoke.mockResolvedValueOnce({ accepted: { conversation: "dm", seq: 9, submissionId } });
		expect(await second.give("Publish", { entry: ENTRY, project })).toEqual({ taken: true });
		expect(mocks.invoke.mock.lastCall?.[1].body.submissionId).toBe(submissionId);
	});

	it("checks the original submission when the host writes an unreadable receipt", async () => {
		mocks.invoke.mockResolvedValueOnce(preview).mockRejectedValueOnce({ code: "team_host_error" })
			.mockResolvedValueOnce({ seq: 9, nowMs: 2_000 });
		const ready = await serverOffers("unreadable", () => project).offer!(key, "writer");
		if (!ready.taken) throw new Error("expected preview");
		expect(await ready.give("Publish", MARKER)).toMatchObject({ taken: false, notice: { card: { conversation: key, seq: 9 } } });
		const { submissionId } = mocks.invoke.mock.calls[1][1].body;
		expect(mocks.invoke.mock.lastCall?.[1].body).toEqual({ schemaVersion: 1, checkOffer: { target, submissionId }, project, binding: "bound" });
	});

	it("opens a new verified generation without forwarding a lost offer or its submission ID", async () => {
		const open = () => serverOffers("replaced", () => project).offer!(key, "writer");
		const lost = { code: "team_unreachable" };
		mocks.invoke.mockResolvedValueOnce(preview).mockRejectedValueOnce(lost).mockRejectedValueOnce(lost);
		const first = await open();
		if (!first.taken) throw new Error("expected preview");
		await first.give("Publish", MARKER, 90_000);
		const { submissionId } = mocks.invoke.mock.calls[1][1].body;
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "secret_not_sent" })
			.mockResolvedValueOnce({ ...preview, binding: "new" });
		const next = await open();
		if (!next.taken) throw new Error("expected fresh preview");
		expect(mocks.invoke.mock.lastCall?.[1].body).toEqual({ schemaVersion: 1, preview: target, project });
		mocks.invoke.mockResolvedValueOnce({ accepted: { conversation: "dm", seq: 10, submissionId: "new" } });
		await next.give("Publish", { entry: ENTRY, project });
		expect(mocks.invoke.mock.lastCall?.[1].body.submissionId).not.toBe(submissionId);
	});

	it("binds a timed offer and its take-back to separate checked previews", async () => {
		let folder = project;
		const offers = serverOffers("stage", () => folder);
		mocks.invoke.mockResolvedValueOnce(preview).mockResolvedValueOnce({ accepted: { conversation: "dm", seq: 8, submissionId: "sent" } });
		const ready = await offers.offer!(key, "writer");
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("hub_personal", {
			backend: { profile: "stage" }, operation: "secret", body: { schemaVersion: 1, preview: target, project },
		});
		if (!ready.taken) throw new Error("expected a verified preview");
		expect(ready.server?.kept).toMatchObject({ values: [entry] });
		expect(await ready.give("Publish", { project, entry: ENTRY }, 3_601_000)).toEqual({ taken: true });
		expect(mocks.invoke.mock.lastCall?.[1]).toEqual({
			backend: { profile: "stage" }, operation: "secret",
			body: { schemaVersion: 1, binding: "bound", project, latestStartMs: expect.any(Number), submissionId: expect.any(String),
				sendFirst: { target, label: "Publish", deadlineMs: 3_601_000 }, choice: { shown: project, entry: ENTRY } },
		});
		folder = "/srv/moved";
		expect(await ready.give("Publish", MARKER)).toMatchObject({ taken: false, notice: { reason: "hosting.kept_moved" } });
		expect(mocks.invoke).toHaveBeenCalledTimes(2);
		mocks.invoke.mockResolvedValueOnce({ binding: "offer", offer: { label: "Publish", source: "computer", uses: [], earlier: 0 },
			cards: [{ seq: 8, givenAtMs: 1_000, untilMs: 3_601_000, timed: true, state: "held" }] })
			.mockResolvedValueOnce({ takenBack: true });
		const sent = await offers.sent!(key, 8);
		expect(await sent?.takeBack?.()).toEqual({ taken: true });
		expect(mocks.invoke.mock.lastCall?.[1]).toEqual({ backend: { profile: "stage" }, operation: "secret",
			body: { schemaVersion: 1, takeBack: { conversation: "dm", seq: 8 }, binding: "offer" } });
	});
});
