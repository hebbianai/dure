import { describe, expect, it, vi } from "vitest";
import {
	createRecentSessionHistoryResource,
	recentSessionHistoryScopeKey,
} from "@/lib/sessions/recentSessionHistoryResource";
import type { SshHostConfig } from "@/types";

const conversation = {
	provider: "claude" as const,
	id: "conversation-1",
	title: "Warm history",
	mtime: 1,
	cwd: "/repo",
	resumeCapability: "exact" as const,
	executionLocation: "local" as const,
};

describe("recent session history resource", () => {
	it("shares one in-flight load across simultaneous sidebar consumers", async () => {
		let resolveLoad!: (entries: readonly (typeof conversation)[]) => void;
		const pending = new Promise<readonly (typeof conversation)[]>((resolve) => {
			resolveLoad = resolve;
		});
		const load = vi.fn().mockReturnValue(pending);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];

		const first = resource.ensureLoaded(hosts);
		const second = resource.ensureLoaded(hosts);
		expect(load).toHaveBeenCalledTimes(1);
		resolveLoad([conversation]);
		await Promise.all([first, second]);

		expect(
			resource.getSnapshot(recentSessionHistoryScopeKey(hosts)).loadState,
		).toBe("ready");
	});

	it("deduplicates fresh remount loads and revalidates only after staleness", async () => {
		let now = 1_000;
		const load = vi.fn().mockResolvedValue([conversation]);
		const resource = createRecentSessionHistoryResource(load, {
			now: () => now,
			staleAfterMs: 30_000,
		});
		const hosts: SshHostConfig[] = [];
		const scopeKey = recentSessionHistoryScopeKey(hosts);

		await resource.ensureLoaded(hosts);
		await resource.ensureLoaded(hosts);

		expect(load).toHaveBeenCalledTimes(1);
		expect(resource.getSnapshot(scopeKey)).toMatchObject({
			entries: [conversation],
			loadState: "ready",
		});

		now += 30_001;
		await resource.ensureLoaded(hosts);
		expect(load).toHaveBeenCalledTimes(2);
	});

	it("keeps the last successful entries visible during refresh and failure", async () => {
		let rejectRefresh!: (reason?: unknown) => void;
		const refresh = new Promise<readonly (typeof conversation)[]>(
			(_resolve, reject) => {
				rejectRefresh = reject;
			},
		);
		const load = vi
			.fn()
			.mockResolvedValueOnce([conversation])
			.mockReturnValueOnce(refresh);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const scopeKey = recentSessionHistoryScopeKey(hosts);
		await resource.refresh(hosts);

		const request = resource.refresh(hosts);
		expect(resource.getSnapshot(scopeKey)).toMatchObject({
			entries: [conversation],
			loadState: "loading",
		});
		rejectRefresh(new Error("temporary scan failure"));
		await request;

		expect(resource.getSnapshot(scopeKey)).toMatchObject({
			entries: [conversation],
			loadState: "error",
		});
	});

	it("does not let an older refresh overwrite the newest provider snapshot", async () => {
		let resolveOlder!: (entries: readonly (typeof conversation)[]) => void;
		let resolveNewer!: (entries: readonly (typeof conversation)[]) => void;
		const older = new Promise<readonly (typeof conversation)[]>((resolve) => {
			resolveOlder = resolve;
		});
		const newer = new Promise<readonly (typeof conversation)[]>((resolve) => {
			resolveNewer = resolve;
		});
		const newestConversation = {
			...conversation,
			id: "conversation-newest",
			title: "Newest history",
		};
		const load = vi
			.fn()
			.mockReturnValueOnce(older)
			.mockReturnValueOnce(newer);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const scopeKey = recentSessionHistoryScopeKey(hosts);

		const olderRequest = resource.refresh(hosts);
		const newerRequest = resource.refresh(hosts);
		resolveNewer([newestConversation]);
		await newerRequest;
		resolveOlder([conversation]);
		await olderRequest;

		expect(resource.getSnapshot(scopeKey)).toMatchObject({
			entries: [newestConversation],
			loadState: "ready",
		});
	});

	it("lists one source again and keeps what the others said", async () => {
		const remote = {
			...conversation,
			id: "conversation-remote",
			executionLocation: "ssh" as const,
			hostId: "build",
		};
		const renamed = { ...conversation, title: "Renamed", mtime: 2 };
		let resolveAll!: (entries: readonly (typeof conversation)[]) => void;
		const load = vi
			.fn()
			.mockResolvedValueOnce([conversation, remote])
			.mockReturnValueOnce(
				new Promise((resolve) => {
					resolveAll = resolve;
				}),
			)
			.mockResolvedValueOnce([renamed])
			.mockResolvedValueOnce([]);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const scopeKey = recentSessionHistoryScopeKey(hosts);

		// Nothing is known yet, so one source alone is not enough.
		await resource.refresh(hosts, new Set(["local"]));
		expect(load).toHaveBeenLastCalledWith(
			hosts,
			undefined,
			expect.any(Function),
		);

		const everything = resource.refresh(hosts);
		await resource.refresh(hosts, new Set(["local"]));
		expect(load).toHaveBeenLastCalledWith(hosts, "local", expect.any(Function));
		expect(resource.getSnapshot(scopeKey)).toEqual({
			entries: [renamed, remote],
			loadState: "loading",
		});

		// The slower read of everything began before the rename, and before the
		// other host lost its conversation.
		resolveAll([conversation]);
		await everything;
		expect(resource.getSnapshot(scopeKey)).toEqual({
			entries: [renamed],
			loadState: "ready",
		});

		await resource.refresh(hosts, new Set(["local"]));
		expect(resource.getSnapshot(scopeKey).entries).toEqual([]);
	});

	it("keeps what a host said while it cannot be read, and asks it again", async () => {
		const remote = {
			...conversation,
			id: "conversation-remote",
			executionLocation: "ssh" as const,
			hostId: "build",
		};
		const later = { ...remote, id: "conversation-later", mtime: 2 };
		let asleep = false;
		let onBuild = [remote];
		const load = vi.fn(
			async (
				_hosts: readonly SshHostConfig[],
				sourceKey: string | undefined,
				onUnread: (key: string) => void,
			) => {
				if (sourceKey === "local") return [conversation];
				if (asleep) onUnread("ssh:build");
				const build = asleep ? [] : onBuild;
				return sourceKey === undefined ? [conversation, ...build] : build;
			},
		);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const scopeKey = recentSessionHistoryScopeKey(hosts);
		const asked = () => load.mock.calls.map((call) => call[1]);
		await resource.refresh(hosts);

		asleep = true;
		await resource.refresh(hosts, new Set(["ssh:build"]));
		await resource.refresh(hosts);
		expect(resource.getSnapshot(scopeKey)).toEqual({
			entries: [conversation, remote],
			loadState: "ready",
		});

		// It wakes up. The next change anywhere asks it too.
		asleep = false;
		onBuild = [later];
		load.mockClear();
		await resource.refresh(hosts, new Set(["local"]));
		await vi.waitFor(() =>
			expect(resource.getSnapshot(scopeKey)).toEqual({
				entries: [later, conversation],
				loadState: "ready",
			}),
		);
		expect(asked()).toEqual(["local", "ssh:build"]);

		// It answered, so it is left alone again.
		await resource.refresh(hosts, new Set(["local"]));
		expect(asked()).toEqual(["local", "ssh:build", "local"]);
	});

	it("takes an earlier answer over a later failure", async () => {
		const remote = {
			...conversation,
			id: "conversation-remote",
			executionLocation: "ssh" as const,
			hostId: "build",
		};
		let answer!: () => void;
		const load = vi
			.fn()
			.mockReturnValueOnce(
				new Promise((resolve) => {
					answer = () => resolve([conversation, remote]);
				}),
			)
			.mockImplementation(async (_hosts, sourceKey, onUnread) => {
				onUnread(sourceKey);
				return [];
			});
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const first = resource.refresh(hosts);
		await resource.refresh(hosts, new Set(["ssh:build"]));
		answer();
		await first;

		expect(resource.getSnapshot(recentSessionHistoryScopeKey(hosts))).toEqual({
			entries: [conversation, remote],
			loadState: "ready",
		});
	});

	it("reads one source once at a time, and once more for all that came meanwhile", async () => {
		const reading = new Map<string, number>();
		const ends: (() => void)[] = [];
		const asked: string[] = [];
		const load = vi.fn(
			async (
				_hosts: readonly SshHostConfig[],
				sourceKey: string | undefined,
				onUnread: (key: string) => void,
			) => {
				if (sourceKey === undefined) return [conversation];
				asked.push(sourceKey);
				const now = (reading.get(sourceKey) ?? 0) + 1;
				reading.set(sourceKey, now);
				expect(now).toBe(1);
				await new Promise<void>((resolve) => ends.push(resolve));
				reading.set(sourceKey, 0);
				// The host never answers, so every change asks it again.
				if (sourceKey === "ssh:build") onUnread(sourceKey);
				return sourceKey === "local" ? [conversation] : [];
			},
		);
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		await resource.refresh(hosts);
		const end = async () => {
			for (const resolve of ends.splice(0)) resolve();
			await new Promise((resolve) => setTimeout(resolve));
		};

		const change = (...keys: string[]) =>
			resource.refresh(hosts, new Set(keys));
		const changes = [change("local"), change("local", "ssh:build")];
		changes.push(change("local"));
		expect(asked).toEqual(["local", "ssh:build"]);
		await end();
		expect(asked).toEqual(["local", "ssh:build", "local"]);
		await end();
		await Promise.all(changes);

		// The next change asks the host again. One on the host itself while it
		// is asked waits for that read.
		const here = change("local");
		expect(asked.slice(3)).toEqual(["local", "ssh:build"]);
		const onHost = change("ssh:build");
		expect(asked).toHaveLength(5);
		await end();
		expect(asked.slice(5)).toEqual(["ssh:build"]);
		await end();
		await Promise.all([here, onHost]);
		expect(asked).toHaveLength(6);
	});

	it("asks each host that cannot be read once for every change", async () => {
		const asked: (string | undefined)[] = [];
		const hosts: SshHostConfig[] = [];
		const asleep = ["ssh:a", "ssh:b", "ssh:c"];
		const resource = createRecentSessionHistoryResource(
			async (_hosts, sourceKey, onUnread) => {
				asked.push(sourceKey);
				for (const key of sourceKey === undefined ? asleep : [sourceKey]) {
					// Each gives up at another moment.
					await Promise.resolve();
					if (key !== "local") onUnread(key);
				}
				return sourceKey === "local" ? [conversation] : [];
			},
		);
		const settled = () => new Promise((resolve) => setTimeout(resolve));
		await resource.refresh(hosts);
		for (const keys of [["local"], ["local", ...asleep], ["ssh:b"]]) {
			asked.length = 0;
			await resource.refresh(hosts, new Set(keys));
			await settled();
			expect([...asked].sort()).toEqual(
				[...new Set([...keys, ...asleep])].sort(),
			);
		}
	});

	it("does not bring back what a later read of everything no longer found", async () => {
		const gone = {
			...conversation,
			id: "conversation-gone",
			executionLocation: "ssh" as const,
			hostId: "build",
		};
		let endSlow!: () => void;
		const load = vi
			.fn()
			.mockReturnValueOnce(
				new Promise((resolve) => {
					endSlow = () => resolve([conversation, gone]);
				}),
			)
			.mockResolvedValueOnce([conversation])
			.mockImplementationOnce(async (_hosts, sourceKey, onUnread) => {
				onUnread(sourceKey);
				return [];
			});
		const resource = createRecentSessionHistoryResource(load);
		const hosts: SshHostConfig[] = [];
		const slow = resource.refresh(hosts);
		await resource.refresh(hosts);
		await resource.refresh(hosts, new Set(["ssh:build"]));
		endSlow();
		await slow;

		expect(resource.getSnapshot(recentSessionHistoryScopeKey(hosts))).toEqual({
			entries: [conversation],
			loadState: "ready",
		});
	});

	it("counts freshness from the read that answers, not from one it replaced", async () => {
		let now = 1_000;
		const ends: (() => void)[] = [];
		const load = vi.fn(
			() =>
				new Promise<readonly (typeof conversation)[]>((resolve) => {
					ends.push(() => resolve([conversation]));
				}),
		);
		const resource = createRecentSessionHistoryResource(load, {
			now: () => now,
			staleAfterMs: 30_000,
		});
		const hosts: SshHostConfig[] = [];
		const slow = resource.refresh(hosts);
		const answer = resource.refresh(hosts);
		ends[1]?.();
		await answer;
		const shown = resource.getSnapshot(recentSessionHistoryScopeKey(hosts));
		now += 29_000;
		ends[0]?.();
		await slow;
		expect(resource.getSnapshot(recentSessionHistoryScopeKey(hosts))).toBe(
			shown,
		);

		now += 2_000;
		void resource.ensureLoaded(hosts);
		expect(load).toHaveBeenCalledTimes(3);
	});

	it("does not retain plaintext SSH passwords in cache scope identities", () => {
		const host: SshHostConfig = {
			id: "build",
			name: "Build Mac",
			host: "build.test",
			port: 22,
			user: "agent",
			auth: "password",
			password: "do-not-cache-this",
		};

		const scopeKey = recentSessionHistoryScopeKey([host]);
		expect(scopeKey).not.toContain(host.password ?? "");
		expect(scopeKey).toContain("build.test");
	});
});
