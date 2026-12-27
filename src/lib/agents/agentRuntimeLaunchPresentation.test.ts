import { describe, expect, it, vi } from "vitest";
import {
	type AgentRuntimeLaunchPresentation,
	projectAgentRuntimeLaunchPresentation,
	restartReadyAt,
} from "@/lib/agents/agentRuntimeLaunchPresentation";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const routeA = testDureBackendRouteAuthority("backend-a", "generation-a");
const routeB = testDureBackendRouteAuthority("backend-b", "generation-b");

function presentation(
	selectionRevision: number,
	model: string,
	ownerKey = "owner-current",
	routeAuthority = routeA,
): AgentRuntimeLaunchPresentation {
	return {
		ownerKey,
		routeAuthority,
		selectionRevision,
		launchSelection: {
			model,
			effort: "high",
			permissionMode: "default",
		},
	};
}

describe("projectAgentRuntimeLaunchPresentation", () => {
	it("replaces an older complete snapshot", () => {
		expect(
			projectAgentRuntimeLaunchPresentation(
				presentation(2, "old"),
				presentation(3, "new"),
			).launchSelection.model,
		).toBe("new");
	});

	it("does not let an older response overwrite the same backend route", () => {
		const newest = presentation(3, "new");
		expect(
			projectAgentRuntimeLaunchPresentation(newest, presentation(2, "old")),
		).toBe(newest);
	});

	it("keeps the first sight of an undated restart across a route change", () => {
		vi.useFakeTimers();
		try {
			const pendingNativeRehost = {
				state: "applying" as const,
				operationId: "held",
			};
			const first = projectAgentRuntimeLaunchPresentation(undefined, {
				...presentation(9, "first"),
				pendingNativeRehost,
			});
			const deadline = restartReadyAt(first, undefined);
			vi.advanceTimersByTime(29_000);
			const next = projectAgentRuntimeLaunchPresentation(first, {
				...presentation(1, "next", first.ownerKey, routeB),
				pendingNativeRehost,
			});
			expect(next.routeAuthority).toEqual(routeB);
			expect(restartReadyAt(next, undefined)).toBe(deadline);
		} finally {
			vi.useRealTimers();
		}
	});

	it("accepts a replacement backend route when its revision restarts lower", () => {
		expect(
			projectAgentRuntimeLaunchPresentation(
				presentation(9, "retired", "owner-retired", routeA),
				presentation(1, "replacement", "owner-replacement", routeB),
			).launchSelection.model,
		).toBe("replacement");
	});
});
