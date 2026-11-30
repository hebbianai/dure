import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { installAgentRuntimeChangeWatch } from "@/lib/agents/agentRuntimeChangeWatch";
import type { AgentRuntimeProjectionRefreshHintV1 } from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import {
	backendFeedRetryDelayMs,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import type { DureAgentRuntimeChangeEventV1 } from "@/lib/ipc/dureAgentRuntimeChanges";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const nativeAgent = (id: string, backendProfileId = "local"): Agent =>
	agentFixture({
		id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			workspaceId: `workspace-${id}`,
			backendProfileId,
		}),
	});

function fakeBackends() {
	const feeds = new Map<
		string,
		{ emit(event: DureAgentRuntimeChangeEventV1): void; closed: boolean }
	>();
	const subscribe: SubscribeBackendFeed<DureAgentRuntimeChangeEventV1> = vi.fn(
		async (profileId, onEvent) => {
			const feed = {
				closed: false,
				emit: (event: DureAgentRuntimeChangeEventV1) => {
					if (!feed.closed) onEvent(event);
				},
			};
			feeds.set(profileId, feed);
			return {
				close: vi.fn(async () => {
					feed.closed = true;
				}),
			};
		},
	);
	return { feeds, subscribe };
}

async function flush(): Promise<void> {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

const cleanups: Array<() => void> = [];

function install() {
	const hints: AgentRuntimeProjectionRefreshHintV1[] = [];
	const backends = fakeBackends();
	cleanups.push(
		installAgentRuntimeChangeWatch(
			(hint) => hints.push(hint),
			backends.subscribe,
		),
	);
	return { hints, ...backends };
}

const hinted = (hints: AgentRuntimeProjectionRefreshHintV1[]) =>
	hints.map((hint) => hint.agentId);

beforeEach(() => {
	vi.useFakeTimers();
	useStore.setState({
		agents: [nativeAgent("agent-1"), nativeAgent("agent-2")],
		projects: [project],
	});
});

afterEach(() => {
	for (const stop of cleanups.splice(0).reverse()) stop();
	vi.useRealTimers();
	useStore.setState({ agents: [], projects: [] });
});

it("hints each Agent the backend names, as new evidence from the backend each time", async () => {
	const { feeds, hints, subscribe } = install();
	await flush();
	expect(subscribe).toHaveBeenCalledOnce();
	// Opening the feed alone asks nothing: startup reads come from the census.
	expect(hints).toEqual([]);

	feeds
		.get("local")
		?.emit({ kind: "changed", agentIds: ["agent-1", "agent-gone"] });
	feeds.get("local")?.emit({ kind: "changed", agentIds: ["agent-1"] });

	expect(hinted(hints)).toEqual(["agent-1", "agent-1"]);
	expect(hints.every((hint) => hint.origin === "backend")).toBe(true);
	expect(hints[0]?.evidence).not.toBe(hints[1]?.evidence);
});

it("hints every Agent of the backend on a resync, and only that backend's", async () => {
	useStore.setState({
		agents: [
			nativeAgent("agent-1"),
			nativeAgent("agent-2"),
			nativeAgent("agent-remote", "ssh-build"),
		],
	});
	const { feeds, hints, subscribe } = install();
	await flush();
	expect(subscribe).toHaveBeenCalledTimes(2);

	feeds.get("local")?.emit({ kind: "resync" });
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);

	feeds.get("ssh-build")?.emit({ kind: "changed", agentIds: ["agent-1"] });
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);
});

it("rereads a backend's Agents after its feed reopens from a failure", async () => {
	const { feeds, hints, subscribe } = install();
	await flush();
	feeds.get("local")?.emit({
		kind: "error",
		error: new Error("gone") as never,
	});
	expect(hints).toEqual([]);

	await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(0));
	expect(subscribe).toHaveBeenCalledTimes(2);
	// Changes during the gap may have been missed.
	expect(hinted(hints)).toEqual(["agent-1", "agent-2"]);
});

it("watches only the backends of Agents the reconciler reads", async () => {
	useStore.setState({
		agents: [
			agentFixture({
				id: "agent-chat",
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-chat",
				},
			}),
		],
	});
	const { subscribe } = install();
	await flush();
	expect(subscribe).not.toHaveBeenCalled();

	useStore.setState({ agents: [nativeAgent("agent-1")] });
	await flush();
	expect(subscribe).toHaveBeenCalledWith("local", expect.any(Function));
});
