import { afterEach, expect, it, vi } from "vitest";
import { watchAgentChanges } from "@/lib/agents/agentChangeWatch";
import type { DureAgentChangeEventV1 } from "@/lib/ipc/dureAgentChanges";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

afterEach(() => {
	vi.useRealTimers();
	useStore.setState({ agents: [] });
});

const on = (id: string, backendProfileId: string) => ({
	id,
	runtimeBinding: {
		runtime: "hmux_managed_v1",
		source: "ssh",
		backendProfileId,
	},
});

it("follows each backend an Agent runs on, and takes an opened feed for any change", async () => {
	vi.useFakeTimers();
	useStore.setState({
		agents: [
			on("a", "build"),
			on("b", "build"),
			on("c", "gpu"),
			{ id: "nowhere" },
		] as unknown as StoreState["agents"],
	});
	const feeds = new Map<string, (event: DureAgentChangeEventV1) => void>();
	const heard: [string, readonly string[] | undefined][] = [];
	const stop = watchAgentChanges(
		async (profileId, onEvent) => {
			feeds.set(profileId, onEvent);
			return { close: async () => undefined };
		},
		(profileId, agentIds) => heard.push([profileId, agentIds]),
	);
	await vi.advanceTimersByTimeAsync(0);
	// A change before the feed opened was told to nobody here.
	expect(heard.splice(0)).toEqual([
		["build", undefined],
		["gpu", undefined],
	]);
	feeds.get("build")?.({ kind: "changed", agentIds: ["b"] });
	feeds.get("gpu")?.({ kind: "resync" });
	expect(heard.splice(0)).toEqual([
		["build", ["b"]],
		["gpu", undefined],
	]);
	// Nor was one while it was closed.
	feeds.get("build")?.({ kind: "error", error: new Error("gone") as never });
	expect(heard).toEqual([]);
	await vi.advanceTimersByTimeAsync(10_000);
	expect(heard).toEqual([["build", undefined]]);
	stop();
});
