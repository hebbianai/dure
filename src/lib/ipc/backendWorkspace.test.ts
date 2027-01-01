import { beforeEach, describe, expect, it, vi } from "vitest";
import { backendCalls, backendWorkspace, openBackendConversation } from "@/lib/ipc/backendWorkspace";
import { secretCalls, serverOnce } from "@/lib/ipc/personalWorkspace";
import { createSecretActions } from "@/lib/team/client/secretActions";
import { conversationKey } from "@/lib/team/teamModel";
import { noticeKey } from "@/lib/team/teamNotices";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const OPEN = { on: false, organizationId: "org-build", person: "prn-me" };
const KEEPS = ["kept_notices.v1", "conversations.recent.v1"];
const says = (personal: unknown) => mocks.invoke.mockResolvedValue({ schemaVersion: 1, personal });

beforeEach(() => {
	mocks.invoke.mockReset();
});

describe("a server's workspace", () => {
	it("runs one inspection at a time for a server even across conversation views", async () => {
		let finish!: (value: unknown) => void;
		const reply = { binding: "one", ready: true, nowMs: 1, cards: [] };
		mocks.invoke.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; })).mockResolvedValue(reply);
		const card = { conversation: "dm", seq: 1, agent: "a", message: "m", name: "KEY", label: "Key", command: "./release", folder: "/srv" };
		const first = serverOnce("build")(card, { inspect: {} });
		const second = serverOnce("build")({ ...card, seq: 2 }, { inspect: {} });
		await Promise.resolve();
		expect(mocks.invoke).toHaveBeenCalledOnce();
		expect(await serverOnce("other")(card, { inspect: {} })).toMatchObject({ binding: "one" });
		expect(mocks.invoke).toHaveBeenCalledTimes(2);
		finish(reply);
		await Promise.all([first, second]);
		expect(mocks.invoke).toHaveBeenCalledTimes(3);
	});

	it("exposes server offers only with the server revocation capability", async () => {
		says({ ...OPEN, features: [...KEEPS, "agent_secret.server_once.v1", "agent_secret.kept.v1"] });
		expect(await backendWorkspace("stage")).not.toHaveProperty("keepsSecrets");
		says({ ...OPEN, features: [...KEEPS, "agent_secret.server_kept.v1"] });
		expect(await backendWorkspace("stage")).toHaveProperty("keepsSecrets", true);
		expect(await backendWorkspace("stage")).not.toHaveProperty("secrets");
		expect(await backendWorkspace("local")).not.toHaveProperty("keepsSecrets");
	});

	it("offers the read-only lookup only while this backend advertises it", async () => {
		says({ ...OPEN, features: [...KEEPS, "conversations.direct_with.v1"] });
		expect(await backendWorkspace("build")).toMatchObject({ directWith: true });
		expect(await backendWorkspace("local")).toMatchObject({ directWith: true });
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("build")).not.toHaveProperty("directWith");
	});

	it("waits out a shared status that predates the first open and reads again", async () => {
		let finish!: (value: unknown) => void;
		mocks.invoke.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
		says({ ...OPEN, features: KEEPS });
		const before = backendWorkspace("build");
		const after = backendWorkspace("build", "afterOpen");
		expect(mocks.invoke).toHaveBeenCalledOnce();
		finish({ schemaVersion: 1, personal: { on: false, features: KEEPS } });
		expect(await before).toEqual({ says: "empty" });
		expect(await after).toMatchObject({ says: "open" });
		expect(mocks.invoke).toHaveBeenCalledTimes(2);
	});

	it("shares an in-flight status per backend even when refused", async () => {
		mocks.invoke.mockRejectedValue({ code: "team_hosting_failed", because: "server_storage" });
		const statuses = await Promise.all([backendWorkspace("build"), backendWorkspace("build")]);
		expect(mocks.invoke).toHaveBeenCalledOnce();
		expect(statuses).toEqual([{ says: "unreachable" }, { says: "unreachable" }]);
	});

	it("keeps the actual destination on a failed take-back", async () => {
		mocks.invoke.mockRejectedValueOnce({ code: "team_unreachable" });
		const result = await createSecretActions(secretCalls, "sendFirst").takeBack(conversationKey("o", "c"), 1);
		expect(result).toEqual({ taken: false, notice: { reason: "unavailable", profile: "local" } });
		if (!result.notice) throw new Error("Expected the destination of the failed request");
		expect(noticeKey(result.notice.reason, result.notice.profile)).toBe("team.notice.localUnavailable");
	});

	it("is asked as that server's, never as this computer's", async () => {
		says({ ...OPEN, features: KEEPS });
		await backendWorkspace("ssh-build");
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("hub_personal", {
			backend: { profile: "ssh-build" },
			operation: "status",
			body: {},
		});
	});

	it("of this computer is asked over its own link, by the same rules", async () => {
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("local")).toMatchObject({ says: "open" });
		mocks.invoke.mockResolvedValue({});
		await backendCalls("local", "prn-me").watch(undefined, 100);
		expect(mocks.invoke.mock.calls).toEqual([
			["hub_personal", { backend: { profile: "local" }, operation: "status", body: {} }],
			["hub_personal", { backend: { profile: "local" }, operation: "watch", body: { limit: 100 } }],
		]);
	});

	it("is there once the server keeps what its agents say and lists it, whatever its Channels switch says", async () => {
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("ssh-build")).toEqual({
			says: "open",
			workspace: { organization: "org-build", person: "prn-me" },
			files: false,
		});
	});

	it("asks for newer versions only where that backend and this app both know them (#4573)", async () => {
		const reads = ["messages.replace.v1"];
		says({ ...OPEN, features: [...KEEPS, ...reads, "messages.other.v9"] });
		for (const profile of ["local", "ssh-build"])
			expect(await backendWorkspace(profile)).toMatchObject({ workspace: { organization: "org-build", person: "prn-me", reads } });
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("ssh-build")).toMatchObject({ workspace: expect.not.objectContaining({ reads }) });
		mocks.invoke.mockReset();
		mocks.invoke.mockResolvedValue({});
		for (const profile of ["local", "ssh-build"]) {
			const calls = backendCalls(profile, "prn-me");
			await calls.query({ read: "recent" }, reads);
			await calls.watch(undefined, 50, reads);
		}
		const bodies = mocks.invoke.mock.calls.map(([, { body }]) => body);
		expect(bodies).toEqual([
			{ query: { read: "recent" }, reads },
			{ limit: 50, reads },
			{ query: { read: "recent" }, reads },
			{ limit: 50, reads },
		]);
	});

	it("says whether files go there", async () => {
		says({ ...OPEN, features: [...KEEPS, "files.v1"] });
		expect(await backendWorkspace("ssh-build")).toMatchObject({ says: "open", files: true });
	});

	it("says whether a message can say which one it answers, on this computer and on a server (#2825)", async () => {
		says({ ...OPEN, features: [...KEEPS, "conversations.ask.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ says: "open", answers: true });
		expect(await backendWorkspace("ssh-build")).toMatchObject({ says: "open", answers: true });
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("answers");
	});

	it("says whether what was said there can be searched, on this computer and on a server (#3270)", async () => {
		says({ ...OPEN, features: [...KEEPS, "search.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ says: "open", search: true });
		expect(await backendWorkspace("ssh-build")).toMatchObject({ says: "open", search: true });
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("search");
	});

	it("says whether the person can keep an answer as decided, on this computer only (#2846)", async () => {
		says({ ...OPEN, features: [...KEEPS, "conversations.decisions.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ says: "open", decisions: true });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("decisions");
		says({ ...OPEN, features: KEEPS });
		expect(await backendWorkspace("local")).not.toHaveProperty("decisions");
	});

	it("only offers one release on a local backend that holds values and promises it", async () => {
		const features = [...KEEPS, "agent_secret.release_once.v1"];
		says({ ...OPEN, features });
		expect(await backendWorkspace("local")).not.toHaveProperty("secrets");
		says({ ...OPEN, features: [...features, "team.personal_secret.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ secrets: "once" });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("secrets");
		says({ ...OPEN, features: [...KEEPS, "team.personal_secret.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ secrets: "onSuccess" });
	});

	it("keeps values for a project only on a local backend that ends their use", async () => {
		const features = [...KEEPS, "team.personal_secret.v1", "agent_secret.release_once.v1"];
		says({ ...OPEN, features });
		expect(await backendWorkspace("local")).not.toHaveProperty("keepsSecrets");
		says({ ...OPEN, features: [...features, "agent_secret.kept.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ keepsSecrets: true });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("keepsSecrets");
	});

	it("previews a local recipient and sends once to that same conversation", async () => {
		const key = conversationKey("org-build", "dm-agent");
		const target = { conversation: "dm-agent", agentId: "agent-1" };
		says({ ...OPEN, features: [...KEEPS, "team.personal_secret.v1", "agent_secret.release_once.v1", "agent_secret.send_first.v1"] });
		expect(await backendWorkspace("local")).toMatchObject({ secrets: "sendFirst" });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("secrets");
		expect(createSecretActions(secretCalls, "once").offer).toBeUndefined();
		const actions = createSecretActions(secretCalls, "sendFirst");
		mocks.invoke.mockResolvedValueOnce({ ready: true, agent: "Writer" });
		const preview = await actions.offer?.(key, target.agentId);
		if (!preview?.taken) throw new Error("preview refused");
		expect(preview.agent).toBe("Writer");
		expect(mocks.invoke.mock.lastCall?.[1].body.preview).toEqual(target);
		mocks.invoke.mockResolvedValueOnce({ accepted: { submissionId: "one", conversation: target.conversation, seq: 3 } });
		expect((await preview.give("publish", crypto.randomUUID())).taken).toBe(true);
		const request = mocks.invoke.mock.lastCall?.[1];
		expect(request.operation).toBe("secret");
		expect(request.body.sendFirst.target).toEqual(target);
		mocks.invoke.mockResolvedValueOnce({ unconfirmed: { conversation: target.conversation, seq: 3 } });
		expect(await preview.give("publish", crypto.randomUUID())).toEqual({
			taken: false, notice: { reason: "secret.unknown", card: { conversation: key, seq: 3 } },
		});
		mocks.invoke.mockResolvedValueOnce({ offer: { source: "computer", label: "publish" }, cards: [] });
		expect(await actions.sent?.(key, 3)).toEqual({ label: "publish", held: "none" });
		mocks.invoke.mockResolvedValueOnce({ offer: { source: "phone", phoneName: "Pocket", label: "publish" }, cards: [] });
		expect(await actions.sent?.(key, 3)).toEqual({ label: "publish", phoneName: "Pocket", held: "none" });
		mocks.invoke.mockResolvedValueOnce({ offer: { source: "phone", label: "publish" }, cards: [] });
		expect(await actions.sent?.(key, 3)).toBeUndefined();
		mocks.invoke.mockResolvedValueOnce({ cards: [{ seq: 3, givenAtMs: 1, untilMs: 50, state: "held", phoneName: "Pocket" }] });
		expect(await actions.held(key, 3)).toMatchObject([{ seq: 3, phoneName: "Pocket" }]);
		mocks.invoke.mockResolvedValue({ refused: { refused: "secret.no_room" } });
		expect(await actions.check?.(key, 1)).toEqual({ taken: false, notice: { reason: "secret.no_room" } });
		expect(await actions.offer?.(key, target.agentId)).toEqual({ taken: false, notice: { reason: "secret.no_room" } });
	});

	it("only offers repeated uses with a clock and the local timed send capability", async () => {
		const features = [...KEEPS, "team.personal_secret.v1", "agent_secret.release_once.v1", "agent_secret.send_first.v1",
			"agent_secret.until.v1", "agent_secret.send_first_until.v1"];
		says({ ...OPEN, features });
		expect(await backendWorkspace("local")).toMatchObject({ secrets: "sendFirstUntil" });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("secrets");
		const conversation = "dm-agent";
		const key = conversationKey("org-build", conversation);
		const actions = createSecretActions(secretCalls, "sendFirstUntil");
		const older = createSecretActions(secretCalls, "until");
		mocks.invoke.mockResolvedValue({ ready: true, agent: "Writer", nowMs: 500 });
		expect(await older.offer?.(key, "a")).not.toHaveProperty("clock");
		const preview = await actions.offer?.(key, "a");
		if (!preview?.taken) throw new Error("preview refused");
		expect(preview.clock?.nowMs).toBe(500);
		mocks.invoke.mockResolvedValueOnce({ accepted: { submissionId: "one", conversation, seq: 3 } });
		expect((await preview.give("publish", crypto.randomUUID(), 900)).taken).toBe(true);
		expect(mocks.invoke.mock.lastCall?.[1].body.sendFirst.deadlineMs).toBe(900);
		const uses = [{ atMs: 600, command: "build" }, { atMs: 700, command: "deploy" }];
		const cards = [{ seq: 3, givenAtMs: 500, untilMs: 900, timed: true, state: "held" }];
		mocks.invoke.mockResolvedValue({ cards, offer: { source: "computer", label: "publish", uses, earlier: 2 } });
		expect((await actions.sent?.(key, 3))?.history).toEqual({ uses: [uses[1], uses[0]], earlier: 2 });
		expect(mocks.invoke.mock.lastCall?.[1].body.offer).toEqual({ conversation, seq: 3, until: true });
		expect(await older.sent?.(key, 3)).toBeUndefined();
		expect(mocks.invoke.mock.lastCall?.[1].body.offer).toEqual({ conversation, seq: 3 });
	});

	it("negotiates Until locally and keeps the same card through give, read and acknowledgement", async () => {
		const features = [...KEEPS, "team.personal_secret.v1", "agent_secret.release_once.v1", "agent_secret.send_first.v1", "agent_secret.until.v1"];
		says({ ...OPEN, features });
		expect(await backendWorkspace("local")).toMatchObject({ secrets: "until" });
		expect(await backendWorkspace("ssh-build")).not.toHaveProperty("secrets");
		const key = conversationKey("org-build", "dm-agent");
		const actions = createSecretActions(secretCalls, "until");
		mocks.invoke.mockResolvedValue({ ready: true, nowMs: 500 });
		expect(await actions.check?.(key, 3)).toEqual({ taken: true, nowMs: 500 });
		expect(await createSecretActions(secretCalls, "sendFirst").check?.(key, 3)).toEqual({ taken: true });
		mocks.invoke.mockResolvedValueOnce({ given: {} });
		await actions.give(key, 3, crypto.randomUUID(), 900);
		expect(mocks.invoke.mock.lastCall?.[1].body.give.deadlineMs).toBe(900);
		const stopped = { seq: 3, givenAtMs: 500, untilMs: 900, timed: true, state: "stopped" };
		mocks.invoke.mockResolvedValueOnce({ cards: [stopped] });
		expect(await actions.held(key, 3)).toEqual([stopped]);
		expect(mocks.invoke.mock.lastCall?.[1].body.held).toEqual({ conversation: "dm-agent", seq: 3, until: true });
		actions.told?.(key, 3);
		expect(mocks.invoke.mock.lastCall?.[1].body.told).toEqual({ conversation: "dm-agent", seq: 3 });
	});

	it("reads just the requested card after negotiation and keeps older requests conversation-only", async () => {
		const key = conversationKey("org-build", "dm-agent");
		mocks.invoke.mockResolvedValue({ schemaVersion: 1, cards: [] });
		await createSecretActions(secretCalls, "once").held(key, 7);
		await createSecretActions(secretCalls, "onSuccess").held(key, 7);
		expect(mocks.invoke.mock.calls.map(([, request]) => request.body.held)).toEqual([
			{ conversation: "dm-agent", seq: 7 },
			{ conversation: "dm-agent" },
		]);
	});

	it("needs an update while the server does not offer both", async () => {
		for (const features of [[], ["kept_notices.v1"], ["conversations.recent.v1"], undefined]) {
			says({ ...OPEN, features });
			expect(await backendWorkspace("ssh-build")).toEqual({ says: "old" });
		}
	});

	it("needs an update when the server does not know the request", async () => {
		mocks.invoke.mockRejectedValue({ code: "team_hosting_failed", because: "server_update" });
		expect(await backendWorkspace("ssh-build")).toEqual({ says: "old" });
		mocks.invoke.mockRejectedValue({ code: "team_hosting_failed", because: "update" });
		expect(await backendWorkspace("local")).toEqual({ says: "old" });
	});

	it("has nothing in it before its first message, which is when a backend makes one", async () => {
		says({ on: false, features: KEEPS });
		expect(await backendWorkspace("ssh-build")).toEqual({ says: "empty" });
	});

	it("can't be reached otherwise, and when the workspace there could not be opened", async () => {
		mocks.invoke.mockRejectedValue({ code: "team_unreachable" });
		expect(await backendWorkspace("ssh-build")).toEqual({ says: "unreachable" });
		for (const unavailable of [true, "the disk is full"]) {
			says({ on: false, features: KEEPS, unavailable });
			expect(await backendWorkspace("ssh-build")).toEqual({ says: "unreachable" });
		}
	});

	it("asks for no longer a page than a server may be asked for", async () => {
		mocks.invoke.mockResolvedValue({});
		await backendCalls("ssh-build", "prn-me").watch(undefined, 100);
		expect(mocks.invoke.mock.calls[0]?.[1]).toMatchObject({ body: { limit: 50 } });
	});

	it("opens the person's conversation with an agent there, by the agent's id on that server", async () => {
		mocks.invoke.mockResolvedValue({ schemaVersion: 1, conversation: "cnv-1", principal: "prn-agent" });
		expect(await openBackendConversation("ssh-build", "agent-1")).toEqual({
			conversation: "cnv-1",
			principal: "prn-agent",
		});
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("hub_personal", {
			backend: { profile: "ssh-build" },
			operation: "open",
			body: { agentId: "agent-1" },
		});
	});

	it("says why an agent's conversation could not be opened", async () => {
		mocks.invoke.mockRejectedValue({ code: "team_hosting_failed", because: "server_agent_unknown" });
		const gone = await openBackendConversation("ssh-build", "agent-1");
		expect(gone).toEqual({ refused: { reason: "hosting.server_agent_unknown" } });
		expect(noticeKey("hosting.server_agent_unknown")).toBe("team.notice.serverAgentUnknown");
		expect(noticeKey("hosting.agent_unknown")).toBe("team.notice.agentUnknown");
		mocks.invoke.mockResolvedValue({ schemaVersion: 1, conversation: "cnv-1" });
		expect(await openBackendConversation("ssh-build", "agent-1")).toEqual({ refused: { reason: "unreadable" } });
	});

	it("is told who the person is there with every request", async () => {
		mocks.invoke.mockResolvedValue({});
		const calls = backendCalls("ssh-build", "prn-me");
		const backend = { profile: "ssh-build", person: "prn-me" };
		await calls.query({ read: "recent" });
		await calls.command({ do: "mark_read" });
		await calls.watch(undefined, 50);
		await calls.watch("k1", 50);
		await calls.upload({ do: "end", upload: "0f1e" });
		await calls.file({ attachment: "att-1" });
		expect(mocks.invoke.mock.calls).toEqual([
			["hub_personal", { backend, operation: "query", body: { query: { read: "recent" } } }],
			["hub_personal", { backend, operation: "command", body: { command: { do: "mark_read" } } }],
			["hub_personal", { backend, operation: "watch", body: { limit: 50 } }],
			["hub_personal", { backend, operation: "watch", body: { limit: 50, cursor: "k1" } }],
			["hub_personal", { backend, operation: "upload", body: { do: "end", upload: "0f1e" } }],
			["hub_personal", { backend, operation: "file", body: { attachment: "att-1" } }],
		]);
	});
});
