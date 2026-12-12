import { describe, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { SshHostConfig } from "@/types";
import {
	type RecentSessionHistoryLiveState,
	recentSessionHistoryTitleTransitions,
	startRecentSessionHistoryLiveRefresh,
} from "./recentSessionHistoryLiveRefresh";

function runtime(
	activity: HmuxAgentRuntimeState["activity"],
	turnCompletedCount?: string,
): HmuxAgentRuntimeState {
	return {
		terminalEpoch: "terminal-a",
		revision: "1",
		observedThroughOutputSeq: "1",
		lifecycle: "running",
		activity,
		attention: "none",
		source: "provider_event",
		...(turnCompletedCount === undefined ? {} : { turnCompletedCount }),
	};
}

function state(
	overrides: Partial<RecentSessionHistoryLiveState> = {},
): RecentSessionHistoryLiveState {
	return {
		sessionActivity: {},
		sessionAgentRuntimeState: {},
		agents: [],
		projects: [],
		sshHosts: [],
		...overrides,
	};
}

function agentOn(
	sessionId: string,
	source: "local" | "ssh",
	hostId: string,
): RecentSessionHistoryLiveState["agents"][number] {
	return {
		sessionId,
		projectId: "project",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source,
			hostId,
			sessionId,
			workspaceId: "workspace",
		} as RecentSessionHistoryLiveState["agents"][number]["runtimeBinding"],
	};
}

function savedHost(id: string): SshHostConfig {
	return {
		id,
		name: id,
		host: `${id}.test`,
		port: 22,
		user: "agent",
		auth: "auto",
	};
}

function fakeStore(initial: RecentSessionHistoryLiveState) {
	let current = initial;
	const listeners = new Set<() => void>();
	return {
		getState: () => current,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		set(next: RecentSessionHistoryLiveState) {
			current = next;
			for (const listener of listeners) listener();
		},
	};
}

describe("recent session history title transitions", () => {
	it("refreshes when a prompt is submitted", () => {
		const before = state();
		const after = state({
			sessionActivity: { "session-a": { text: "ship it", at: 10 } },
		});
		expect(recentSessionHistoryTitleTransitions(before, after)).toEqual([
			"session-a",
		]);
	});

	it("refreshes when a turn completes", () => {
		const before = state({
			sessionAgentRuntimeState: { "session-a": runtime("working", "1") },
		});
		const waiting = state({
			sessionAgentRuntimeState: { "session-a": runtime("waiting", "1") },
		});
		const counted = state({
			sessionAgentRuntimeState: { "session-a": runtime("working", "2") },
		});
		expect(recentSessionHistoryTitleTransitions(before, waiting)).toEqual([
			"session-a",
		]);
		expect(recentSessionHistoryTitleTransitions(before, counted)).toEqual([
			"session-a",
		]);
	});

	it("ignores unrelated store writes and a turn that merely starts", () => {
		const before = state({
			sessionActivity: { "session-a": { text: "ship it", at: 10 } },
			sessionAgentRuntimeState: { "session-a": runtime("waiting", "1") },
		});
		const same = state({
			sessionActivity: before.sessionActivity,
			sessionAgentRuntimeState: before.sessionAgentRuntimeState,
			sshHosts: [],
		});
		const started = state({
			sessionActivity: before.sessionActivity,
			sessionAgentRuntimeState: { "session-a": runtime("working", "1") },
		});
		expect(recentSessionHistoryTitleTransitions(before, same)).toEqual([]);
		expect(recentSessionHistoryTitleTransitions(before, started)).toEqual([]);
	});
});

describe("startRecentSessionHistoryLiveRefresh", () => {
	it("runs one debounced refresh for a burst of transitions, then stops", () => {
		vi.useFakeTimers();
		try {
			const store = fakeStore(state());
			const refresh = vi.fn(() => Promise.resolve());
			const stop = startRecentSessionHistoryLiveRefresh({
				store,
				refresh,
				debounceMs: 100,
			});

			store.set(
				state({ sessionActivity: { "session-a": { text: "one", at: 1 } } }),
			);
			vi.advanceTimersByTime(60);
			store.set(
				state({ sessionActivity: { "session-a": { text: "two", at: 2 } } }),
			);
			vi.advanceTimersByTime(60);
			expect(refresh).not.toHaveBeenCalled();
			vi.advanceTimersByTime(40);
			expect(refresh).toHaveBeenCalledTimes(1);

			stop();
			store.set(
				state({ sessionActivity: { "session-a": { text: "three", at: 3 } } }),
			);
			vi.advanceTimersByTime(200);
			expect(refresh).toHaveBeenCalledTimes(1);
		} finally {
			vi.useRealTimers();
		}
	});

	it("lists only the source an agent worked in, one read at a time", async () => {
		vi.useFakeTimers();
		try {
			const known = {
				agents: [
					agentOn("local-a", "local", "local"),
					agentOn("local-b", "local", "local"),
					agentOn("remote-a", "ssh", "build"),
					// A chat agent has no terminal; its project says where it works.
					{ sessionId: "chat-a", projectId: "on-build" },
				],
				projects: [
					{ id: "on-build", kind: "ssh" as const, sshHostId: "build" },
				],
				sshHosts: [savedHost("build"), savedHost("spare")],
			};
			const store = fakeStore(state(known));
			const finish: (() => void)[] = [];
			const refresh = vi.fn(
				(_hosts: readonly unknown[], _sourceKey: string) =>
					new Promise<void>((resolve) => {
						finish.push(resolve);
					}),
			);
			const stop = startRecentSessionHistoryLiveRefresh({
				store,
				refresh,
				debounceMs: 100,
			});
			const sources = () => refresh.mock.calls.map((call) => call[1]);
			let at = 0;
			const prompt = async (...sessionIds: string[]) => {
				at += 1;
				store.set(
					state({
						...known,
						sessionActivity: {
							...store.getState().sessionActivity,
							...Object.fromEntries(
								sessionIds.map((id) => [id, { text: "go", at }]),
							),
						},
					}),
				);
				await vi.advanceTimersByTimeAsync(100);
			};

			await prompt("local-a", "local-b");
			expect(sources()).toEqual(["local"]);

			// Two more changes while that read runs need one more, not two; the
			// other source does not wait for it.
			await prompt("local-a");
			await prompt("local-b", "remote-a");
			expect(sources()).toEqual(["local", "ssh:build"]);
			finish[0]?.();
			await vi.advanceTimersByTimeAsync(0);
			expect(sources()).toEqual(["local", "ssh:build", "local"]);
			for (const done of finish) done();
			await prompt("chat-a");
			expect(sources().slice(3)).toEqual(["ssh:build"]);

			// A shell in which somebody started a CLI may be anywhere. The host
			// that is being read is read again only after that.
			await prompt("a-shell");
			expect(sources().slice(4)).toEqual(["local", "ssh:spare"]);
			finish[3]?.();
			await vi.advanceTimersByTimeAsync(0);
			expect(sources().slice(6)).toEqual(["ssh:build"]);

			await prompt("remote-a");
			stop();
			for (const done of finish) done();
			await vi.advanceTimersByTimeAsync(200);
			expect(refresh).toHaveBeenCalledTimes(7);
		} finally {
			vi.useRealTimers();
		}
	});
});
