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
		agentActivity: {},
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
		id: `agent-${sessionId}`,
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

	it("refreshes when a Chat's turn completes, and not while its words arrive", () => {
		const agents = [agentOn("session-a", "local", "local")];
		const chat = (at: number, activity: "working" | "waiting" | "connecting") =>
			state({
				agents,
				sessionActivity: { "session-a": { text: "ship it", at } },
				agentActivity: { "agent-session-a": activity },
			});
		expect(
			recentSessionHistoryTitleTransitions(chat(10, "working"), chat(20, "working")),
		).toEqual([]);
		expect(
			recentSessionHistoryTitleTransitions(chat(20, "working"), chat(20, "connecting")),
		).toEqual([]);
		expect(
			recentSessionHistoryTitleTransitions(chat(20, "working"), chat(20, "waiting")),
		).toEqual(["session-a"]);
		// The same words sent again are a new prompt.
		expect(
			recentSessionHistoryTitleTransitions(chat(20, "waiting"), chat(30, "waiting")),
		).toEqual(["session-a"]);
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

	it("lists only the places the changed sessions' conversations are kept in", () => {
		vi.useFakeTimers();
		try {
			const known = {
				agents: [
					agentOn("local-a", "local", "local"),
					agentOn("local-b", "local", "local"),
					agentOn("remote-a", "ssh", "build"),
					// A chat agent has no terminal; its project says where it works.
					{ id: "agent-chat-a", sessionId: "chat-a", projectId: "on-build" },
				],
				projects: [
					{ id: "on-build", kind: "ssh" as const, sshHostId: "build" },
				],
				sshHosts: [savedHost("build"), savedHost("spare")],
			};
			const store = fakeStore(state(known));
			const refresh = vi.fn(
				(_hosts: readonly unknown[], _sourceKeys: ReadonlySet<string>) =>
					Promise.resolve(),
			);
			startRecentSessionHistoryLiveRefresh({ store, refresh, debounceMs: 100 });
			let at = 0;
			const listedAfter = (...sessionIds: string[]) => {
				refresh.mockClear();
				at += 1;
				const prompts = sessionIds.map((id) => [id, { text: "go", at }]);
				store.set(
					state({
						...known,
						sessionActivity: {
							...store.getState().sessionActivity,
							...Object.fromEntries(prompts),
						},
					}),
				);
				vi.advanceTimersByTime(100);
				expect(refresh).toHaveBeenCalledTimes(1);
				return [...(refresh.mock.calls[0]?.[1] ?? [])].sort();
			};

			expect(listedAfter("local-a", "local-b")).toEqual(["local"]);
			expect(listedAfter("remote-a", "local-b")).toEqual([
				"local",
				"ssh:build",
			]);
			expect(listedAfter("chat-a")).toEqual(["ssh:build"]);
			// A shell in which somebody started a CLI may be anywhere.
			expect(listedAfter("a-shell", "chat-a")).toEqual([
				"local",
				"ssh:build",
				"ssh:spare",
			]);
		} finally {
			vi.useRealTimers();
		}
	});
});
