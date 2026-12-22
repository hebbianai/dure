import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	discoverProviderConversationsProgressively,
	listProviderConversations,
	loadProviderConversationDetails,
	loadProviderConversationRecord,
} from "@/lib/agents/providerConversationDiscovery";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	listLocal: vi.fn(),
	listRemote: vi.fn(),
	loadLocalRecord: vi.fn(),
	loadRemoteRecord: vi.fn(),
	loadLocalDetails: vi.fn(),
	loadRemoteDetails: vi.fn(),
	hostToOpts: vi.fn((host: SshHostConfig) => ({
		host: host.host,
		user: host.user,
	})),
}));

vi.mock("@/lib/ipc", () => ({
	hostToOpts: mocks.hostToOpts,
	getProviderConversationRecord: mocks.loadLocalRecord,
	getRemoteProviderConversationRecord: mocks.loadRemoteRecord,
	getProviderConversationDetails: mocks.loadLocalDetails,
	getRemoteProviderConversationDetails: mocks.loadRemoteDetails,
	listProviderConversationRecords: mocks.listLocal,
	listRemoteProviderConversationRecords: mocks.listRemote,
}));

const host = (
	id: string,
	auth: SshHostConfig["auth"],
	extra: Partial<SshHostConfig> = {},
): SshHostConfig => ({
	id,
	name: id,
	host: `${id}.test`,
	port: 22,
	user: "agent",
	auth,
	...extra,
});

const record = (id: string, mtime: number, hostId?: string) => ({
	provider: "codex" as const,
	id,
	cwd: "/repo",
	title: id,
	mtime,
	resumeCapability: "exact" as const,
	executionLocation: hostId ? ("ssh" as const) : ("local" as const),
	...(hostId ? { hostId } : {}),
});

beforeEach(() => {
	vi.clearAllMocks();
});

describe("provider conversation discovery", () => {
	it("publishes local records without waiting for a slow remote host", async () => {
		let resolveLocal: (records: ReturnType<typeof record>[]) => void = () =>
			undefined;
		let rejectRemote: (error: Error) => void = () => undefined;
		mocks.listLocal.mockReturnValue(
			new Promise((resolve) => {
				resolveLocal = resolve;
			}),
		);
		mocks.listRemote.mockReturnValue(
			new Promise((_resolve, reject) => {
				rejectRemote = reject;
			}),
		);
		const snapshots: Parameters<
			Parameters<typeof discoverProviderConversationsProgressively>[1]
		>[0][] = [];
		const discovery = discoverProviderConversationsProgressively(
			[host("remote", "auto")],
			(snapshot) => snapshots.push(snapshot),
		);

		expect(
			snapshots[snapshots.length - 1]?.sources.map((source) => source.status),
		).toEqual(["pending", "pending"]);
		resolveLocal([record("local", 10)]);
		await vi.waitFor(() =>
			expect(
				snapshots[snapshots.length - 1]?.records.map(({ id }) => id),
			).toEqual(["local"]),
		);
		expect(snapshots[snapshots.length - 1]).toMatchObject({
			complete: false,
			sources: [
				{ key: "local", status: "succeeded", count: 1 },
				{ key: "ssh:remote", status: "pending", count: 0 },
			],
		});

		rejectRemote(new Error("offline secret detail"));
		await expect(discovery).resolves.toMatchObject({
			complete: true,
			records: [{ id: "local" }],
			sources: [
				{ key: "local", status: "succeeded" },
				{ key: "ssh:remote", status: "failed" },
			],
		});
	});

	it("does not publish settled results after the caller aborts", async () => {
		let resolveLocal: (records: ReturnType<typeof record>[]) => void = () =>
			undefined;
		mocks.listLocal.mockReturnValue(
			new Promise((resolve) => {
				resolveLocal = resolve;
			}),
		);
		const controller = new AbortController();
		const snapshots: unknown[] = [];
		const discovery = discoverProviderConversationsProgressively(
			[],
			(snapshot) => snapshots.push(snapshot),
			controller.signal,
		);
		expect(snapshots).toHaveLength(1);

		controller.abort();
		resolveLocal([record("late", 10)]);
		await discovery;

		expect(snapshots).toHaveLength(1);
	});

	it("merges local and eligible saved hosts while isolating remote failures", async () => {
		mocks.listLocal.mockResolvedValue([record("local", 10)]);
		mocks.listRemote.mockImplementation((hostId: string) => {
			if (hostId === "auto") {
				return Promise.resolve([record("remote", 30, "auto")]);
			}
			if (hostId === "key") return Promise.reject(new Error("offline"));
			if (hostId === "password") {
				return Promise.resolve([record("local", 20, "password")]);
			}
			throw new Error(`unexpected host ${hostId}`);
		});

		const result = await listProviderConversations([
			host("auto", "auto"),
			host("key", "key", { keyPath: "/tmp/key" }),
			host("password", "password", { secretId: "saved" }),
			host("interactive-password", "password"),
			host("missing-key", "key"),
		]);

		expect(result.map(({ id, hostId }) => [id, hostId])).toEqual([
			["remote", "auto"],
			["local", "password"],
			["local", undefined],
		]);
		expect(mocks.listRemote.mock.calls.map(([hostId]) => hostId)).toEqual([
			"auto",
			"key",
			"password",
		]);
	});

	it("reads only the source asked for and names the ones it could not read", async () => {
		const hosts = [host("build", "auto"), host("asleep", "auto")];
		mocks.listLocal.mockResolvedValue([record("here", 1)]);
		mocks.listRemote.mockImplementation((hostId: string) =>
			hostId === "asleep"
				? Promise.reject(new Error("connection timed out"))
				: Promise.resolve([record("there", 2, hostId)]),
		);
		const unread: string[] = [];
		const list = async (sourceKey?: string) =>
			(
				await listProviderConversations(hosts, sourceKey, (key) =>
					unread.push(key),
				)
			).map((conversation) => conversation.id);

		expect(await list("ssh:build")).toEqual(["there"]);
		expect(mocks.listLocal).not.toHaveBeenCalled();
		expect(mocks.listRemote).toHaveBeenCalledTimes(1);
		expect(await list("local")).toEqual(["here"]);
		expect(await list("ssh:gone")).toEqual([]);
		expect(unread).toEqual([]);
		expect(await list("ssh:asleep")).toEqual([]);
		expect(await list()).toEqual(["there", "here"]);
		expect(unread).toEqual(["ssh:asleep", "ssh:asleep"]);
	});

	it("bounds automatic remote discovery to eight eligible hosts", async () => {
		mocks.listLocal.mockResolvedValue([]);
		mocks.listRemote.mockResolvedValue([]);

		const final = await discoverProviderConversationsProgressively(
			Array.from({ length: 12 }, (_, index) => host(`remote-${index}`, "auto")),
			() => undefined,
		);

		expect(mocks.listRemote).toHaveBeenCalledTimes(8);
		expect(final.sources.map((source) => source.key)).toEqual([
			"local",
			...Array.from({ length: 8 }, (_, index) => `ssh:remote-${index}`),
		]);
	});

	it("ignores empty and duplicate remote source identities", async () => {
		mocks.listLocal.mockResolvedValue([]);
		mocks.listRemote.mockResolvedValue([]);

		const final = await discoverProviderConversationsProgressively(
			[
				host("remote", "auto"),
				host("remote", "auto", { name: "duplicate" }),
				host("   ", "auto"),
				host("other", "auto"),
			],
			() => undefined,
		);

		expect(mocks.listRemote.mock.calls.map(([hostId]) => hostId)).toEqual([
			"remote",
			"other",
		]);
		expect(final.sources.map((source) => source.key)).toEqual([
			"local",
			"ssh:remote",
			"ssh:other",
		]);
	});

	it("deduplicates only within the same execution location", async () => {
		mocks.listLocal.mockResolvedValue([record("same", 10), record("same", 5)]);
		mocks.listRemote.mockImplementation((hostId: string) =>
			Promise.resolve([record("same", 20, hostId), record("same", 15, hostId)]),
		);

		const result = await listProviderConversations([host("remote", "auto")]);

		expect(result).toHaveLength(2);
		expect(result.map((candidate) => candidate.executionLocation)).toEqual([
			"ssh",
			"local",
		]);
	});

	it("loads one conversation via the exact single-record IPC without listing", async () => {
		const remote = host("remote", "auto");
		mocks.loadLocalRecord.mockResolvedValue(record("local-conversation", 10));
		mocks.loadRemoteRecord.mockResolvedValue(
			record("remote-conversation", 20, "remote"),
		);

		await expect(
			loadProviderConversationRecord(
				{
					provider: "codex",
					conversationId: "local-conversation",
					executionLocation: "local",
				},
				[remote],
			),
		).resolves.toMatchObject({ id: "local-conversation" });
		await expect(
			loadProviderConversationRecord(
				{
					provider: "codex",
					conversationId: "remote-conversation",
					executionLocation: "ssh",
					hostId: "remote",
				},
				[remote],
			),
		).resolves.toMatchObject({
			id: "remote-conversation",
			hostId: "remote",
		});

		expect(mocks.loadLocalRecord).toHaveBeenCalledWith(
			"codex",
			"local-conversation",
		);
		expect(mocks.loadRemoteRecord).toHaveBeenCalledWith(
			"remote",
			{
				host: "remote.test",
				user: "agent",
			},
			"codex",
			"remote-conversation",
		);
		expect(mocks.listLocal).not.toHaveBeenCalled();
		expect(mocks.listRemote).not.toHaveBeenCalled();
	});

	it("returns undefined when the exact single-record read finds nothing without listing", async () => {
		const remote = host("remote", "auto");
		mocks.loadLocalRecord.mockResolvedValue(null);
		mocks.loadRemoteRecord.mockResolvedValue(null);

		await expect(
			loadProviderConversationRecord(
				{
					provider: "claude",
					conversationId: "missing-local",
					executionLocation: "local",
				},
				[remote],
			),
		).resolves.toBeUndefined();
		await expect(
			loadProviderConversationRecord(
				{
					provider: "claude",
					conversationId: "missing-remote",
					executionLocation: "ssh",
					hostId: "remote",
				},
				[remote],
			),
		).resolves.toBeUndefined();

		expect(mocks.listLocal).not.toHaveBeenCalled();
		expect(mocks.listRemote).not.toHaveBeenCalled();
	});

	it("falls back to listing only when the exact record command is unavailable or unsupported", async () => {
		const remote = host("remote", "auto");
		mocks.loadLocalRecord.mockRejectedValueOnce(
			new Error("Command provider_conversation_record not found"),
		);
		mocks.listLocal.mockResolvedValueOnce([
			record("local-fallback", 10),
			record("other-local", 9),
		]);
		mocks.loadRemoteRecord.mockRejectedValueOnce(
			new Error("provider_conversation_record_unsupported"),
		);
		mocks.listRemote.mockResolvedValueOnce([
			record("remote-fallback", 20, "remote"),
		]);

		await expect(
			loadProviderConversationRecord(
				{
					provider: "codex",
					conversationId: "local-fallback",
					executionLocation: "local",
				},
				[remote],
			),
		).resolves.toMatchObject({ id: "local-fallback" });
		await expect(
			loadProviderConversationRecord(
				{
					provider: "codex",
					conversationId: "remote-fallback",
					executionLocation: "ssh",
					hostId: "remote",
				},
				[remote],
			),
		).resolves.toMatchObject({ id: "remote-fallback", hostId: "remote" });

		expect(mocks.listLocal).toHaveBeenCalledOnce();
		expect(mocks.listRemote).toHaveBeenCalledOnce();
	});

	it("propagates remote transport failures instead of retrying through full listing", async () => {
		const remote = host("asleep", "auto");
		mocks.loadRemoteRecord.mockRejectedValue(new Error("connection timed out"));

		await expect(
			loadProviderConversationRecord(
				{
					provider: "claude",
					conversationId: "remote-conversation",
					executionLocation: "ssh",
					hostId: "asleep",
				},
				[remote],
			),
		).rejects.toThrow("connection timed out");
		expect(mocks.listRemote).not.toHaveBeenCalled();
	});

	it("refuses remote single-record read when the exact saved host is unavailable", async () => {
		await expect(
			loadProviderConversationRecord(
				{
					provider: "claude",
					conversationId: "remote-conversation",
					executionLocation: "ssh",
					hostId: "missing-host",
				},
				[host("other-host", "auto")],
			),
		).rejects.toThrow("provider_conversation_host_unavailable");
		expect(mocks.loadRemoteRecord).not.toHaveBeenCalled();
		expect(mocks.listRemote).not.toHaveBeenCalled();
	});

	it("loads details from the exact local or saved SSH execution host", async () => {
		const remote = host("remote", "auto");
		mocks.loadLocalDetails.mockResolvedValue({ subagents: [], totalCount: 0 });
		mocks.loadRemoteDetails.mockResolvedValue({
			subagents: [],
			totalCount: 0,
		});

		await loadProviderConversationDetails(
			{
				provider: "claude",
				conversationId: "local-conversation",
				executionLocation: "local",
			},
			[remote],
		);
		await loadProviderConversationDetails(
			{
				provider: "claude",
				conversationId: "remote-conversation",
				executionLocation: "ssh",
				hostId: "remote",
			},
			[remote],
		);

		expect(mocks.loadLocalDetails).toHaveBeenCalledWith(
			"claude",
			"local-conversation",
		);
		expect(mocks.loadRemoteDetails).toHaveBeenCalledWith(
			"remote",
			{ host: "remote.test", user: "agent" },
			"claude",
			"remote-conversation",
		);
	});

	it("refuses remote details when the exact saved host is unavailable", async () => {
		await expect(
			loadProviderConversationDetails(
				{
					provider: "claude",
					conversationId: "remote-conversation",
					executionLocation: "ssh",
					hostId: "missing-host",
				},
				[host("other-host", "auto")],
			),
		).rejects.toThrow("provider_conversation_host_unavailable");
		expect(mocks.loadRemoteDetails).not.toHaveBeenCalled();
	});

	it("titles a subagent by its message's own words", async () => {
		const subagent = {
			id: "one",
			title: "[dure send · from lead] Check the links.",
			status: "completed",
			mtime: 1,
		};
		mocks.loadLocalDetails.mockResolvedValue({
			inputAuthority: { kind: "independent" },
			subagents: [subagent],
			totalCount: 1,
		});
		const details = await loadProviderConversationDetails(
			{ provider: "codex", conversationId: "one", executionLocation: "local" },
			[],
		);
		expect(details.subagents).toEqual([{ ...subagent, title: "Check the links." }]);
	});
});
