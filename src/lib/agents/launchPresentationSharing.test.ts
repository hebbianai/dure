import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const broadcast = vi.hoisted(() => ({
	told: [] as [string, unknown][],
	hear: undefined as ((window: string, value: unknown) => void) | undefined,
}));
vi.mock("@/lib/platform/windowBroadcast", () => ({
	currentWindowLabel: () => "main",
	tellWindows: (event: string, value: unknown) =>
		broadcast.told.push([event, value]),
	hearWindows: (
		_event: string,
		read: (value: unknown) => unknown,
		heard: (window: string, value: unknown) => void,
	) => {
		broadcast.hear = (window, value) => {
			const told = read(value);
			if (told !== undefined) heard(window, told);
		};
		return () => {
			broadcast.hear = undefined;
		};
	},
}));

import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import {
	LAUNCH_PRESENTATION_EVENT,
	readLaunchPresentation,
	shareLaunchPresentations,
} from "@/lib/agents/launchPresentationSharing";
import { recordAgentLaunchPresentation } from "@/lib/agents/terminalLaunchPresentation";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const settings = (
	selectionRevision: number,
	model: string | null,
): AgentRuntimeLaunchPresentation => ({
	ownerKey: "owner-1",
	routeAuthority: testDureBackendRouteAuthority("dure-local", "generation-1"),
	selectionRevision,
	launchSelection: { model, effort: null, permissionMode: "default" },
});
const known = () =>
	useStore.getState().agentRuntimeLaunchPresentation["agent-1"];

describe("shareLaunchPresentations", () => {
	let stop: () => void;
	beforeEach(() => {
		broadcast.told.length = 0;
		useStore.setState({
			agents: [agentFixture({ id: "agent-1" })],
			agentRuntimeLaunchPresentation: {},
		});
		stop = shareLaunchPresentations();
	});
	afterEach(() => stop());

	it("keeps the launch settings when another window sends a newer restart state", () => {
		const base = settings(2, "opus");
		broadcast.hear?.("win-2", { agentId: "agent-1",
			presentation: { ...base, pendingNativeRehost: { state: "future", startedAtMs: 1000 } } });
		expect(known()).toEqual({ ...base, pendingNativeRehost: { state: "unavailable" } });
	});

	it("shares and clears a restart without a selection revision change", () => {
		const base = settings(2, "opus");
		const pendingNativeRehost = { state: "applying", operationId: "held-1" };
		broadcast.hear?.("win-2", { agentId: "agent-1", presentation: { ...base, pendingNativeRehost } });
		expect(known()).toMatchObject({ pendingNativeRehost });
		const timed = { ...pendingNativeRehost, startedAtMs: 123456 };
		broadcast.hear?.("win-2", { agentId: "agent-1", presentation: { ...base, pendingNativeRehost: timed } });
		expect(known()?.pendingNativeRehost).toEqual(timed);
		broadcast.hear?.("win-2", { agentId: "agent-1", presentation: base });
		expect(known()).toEqual(base);
	});

	it("tells the other windows what this one learns, once", () => {
		recordAgentLaunchPresentation("agent-1", settings(2, "opus"));
		recordAgentLaunchPresentation("agent-1", settings(2, "opus"));
		expect(broadcast.told).toEqual([
			[
				LAUNCH_PRESENTATION_EVENT,
				{ agentId: "agent-1", presentation: settings(2, "opus") },
			],
		]);
	});

	it("shows a pick made in another window, and does not tell it again", () => {
		recordAgentLaunchPresentation("agent-1", settings(2, "opus"));
		broadcast.told.length = 0;
		broadcast.hear?.("win-2", {
			agentId: "agent-1",
			presentation: settings(3, "sonnet"),
		});
		expect(known()).toEqual(settings(3, "sonnet"));
		// An older one that arrives late changes nothing.
		broadcast.hear?.("win-2", {
			agentId: "agent-1",
			presentation: settings(2, "opus"),
		});
		expect(known()).toEqual(settings(3, "sonnet"));
		expect(broadcast.told).toEqual([]);
	});

	it("keeps nothing for an agent this window does not know on that computer, nor its own word", () => {
		broadcast.hear?.("win-2", {
			agentId: "agent-9",
			presentation: settings(3, "sonnet"),
		});
		broadcast.hear?.("win-2", {
			agentId: "agent-1",
			presentation: {
				...settings(3, "sonnet"),
				routeAuthority: testDureBackendRouteAuthority("dure-far", "far-1", "far"),
			},
		});
		broadcast.hear?.("main", {
			agentId: "agent-1",
			presentation: settings(3, "sonnet"),
		});
		expect(useStore.getState().agentRuntimeLaunchPresentation).toEqual({});
	});
});

describe("readLaunchPresentation", () => {
	it("reads launch settings, and nothing else", () => {
		const told = { agentId: "agent-1", presentation: settings(2, null) };
		expect(readLaunchPresentation(told)).toEqual(told);
		const spoiled = (patch: object) => ({
			...told,
			presentation: { ...told.presentation, ...patch },
		});
		for (const value of [
			null,
			{ agentId: "agent-1" },
			spoiled({ routeAuthority: { profileId: "local" } }),
			spoiled({ selectionRevision: 1.5 }),
			spoiled({ launchSelection: { model: 4, effort: null, permissionMode: "default" } }),
			spoiled({ launchSelection: { model: null, effort: null, permissionMode: "all" } }),
		])
			expect(readLaunchPresentation(value)).toBeUndefined();
	});
});
