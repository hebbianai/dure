import { beforeEach, describe, expect, it } from "vitest";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { projectAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeStoreProjector";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const kept = {
	changeId: "change-1",
	askedRevision: 4,
	choice: { model: { id: "sonnet" } },
	askedAtMs: 1,
	deadlineMs: 2,
};
const routeAuthority = testDureBackendRouteAuthority(
	"backend-1",
	"generation-1",
	"local",
);
/** What a read of the projection says the agent runs with. */
const runsWith = (selectionRevision: number, model: string) => ({
	routeAuthority,
	selectionRevision,
	launchSelection: { model, effort: null, permissionMode: "default" as const },
});
const agent = () => useStore.getState().agents[0];
const shown = () =>
	useStore.getState().agentRuntimeLaunchPresentation[agent().id];

describe("the change an agent's backend keeps for its rest, written alone (#3902)", () => {
	beforeEach(() => {
		useStore.setState({
			agents: [managedAgentFixture()],
			agentRuntimeLaunchPresentation: {},
		});
	});

	it("is written from an answer, which says nothing of what the agent runs with", () => {
		projectAgentRuntimeAtRest(agent().id, kept, "local");
		expect(agent().atRest).toEqual(kept);
		expect(shown()).toBeUndefined();

		projectAgentRuntimeAtRest(agent().id, undefined, "local");
		expect(agent().atRest).toBeUndefined();
	});

	// A pane reads a terminal agent's settings from nowhere else, and draws a
	// waiting model or effort only over them: after a restart of the app.
	it("comes from a read with what the agent runs with, so a pane can draw it", () => {
		projectAgentRuntimeAtRest(agent().id, kept, "local", runsWith(4, "opus"));
		expect(agent().atRest).toEqual(kept);
		expect(shown()).toEqual({
			ownerKey: agentRuntimePresentationOwnerKey(agent()),
			...runsWith(4, "opus"),
		});

		// The same read again writes nothing.
		const before = useStore.getState();
		projectAgentRuntimeAtRest(agent().id, kept, "local", runsWith(4, "opus"));
		expect(useStore.getState().agents).toBe(before.agents);
		expect(useStore.getState().agentRuntimeLaunchPresentation).toBe(
			before.agentRuntimeLaunchPresentation,
		);
	});

	it("projects a saved answer on the same selection and drops it on the next one", () => {
		const run = runsWith(4, "opus");
		projectAgentRuntimeAtRest(agent().id, kept, "local", run);
		projectAgentRuntimeAtRest(agent().id, undefined, "local", { ...run, resumeFromPreference: "full" });
		expect(shown()?.resumeFromPreference).toBe("full");
		projectAgentRuntimeAtRest(agent().id, undefined, "local", runsWith(5, "opus"));
		expect(shown()?.resumeFromPreference).toBeUndefined();
	});

	it("never puts an older selection over the one this window shows", () => {
		projectAgentRuntimeAtRest(agent().id, kept, "local", runsWith(5, "opus"));
		projectAgentRuntimeAtRest(agent().id, kept, "local", runsWith(4, "haiku"));
		expect(shown()?.launchSelection.model).toBe("opus");
	});

	it("records no settings for an agent with nothing waiting, or one this window shows on another backend", () => {
		projectAgentRuntimeAtRest(
			agent().id,
			undefined,
			"local",
			runsWith(4, "opus"),
		);
		projectAgentRuntimeAtRest(agent().id, kept, "ssh-dev", runsWith(4, "opus"));
		expect(agent().atRest).toBeUndefined();
		expect(shown()).toBeUndefined();
	});
});
