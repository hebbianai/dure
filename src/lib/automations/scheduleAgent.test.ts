import { describe, expect, it } from "vitest";
import {
	scheduleAgent,
	scheduleAgentState,
} from "@/lib/automations/scheduleAgent";
import { agentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const projects: Project[] = [
	{ id: "project-1", name: "Project", path: "/repo", kind: "local", isRepo: true },
];
const chat = agentFixture({
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-1",
	},
});

describe("the agent a schedule sends its prompt to (#3508)", () => {
	it("is the agent with that ID on the schedule's backend", () => {
		const state = { agents: [chat], projects };
		expect(scheduleAgent(state, "agent-1", "local")).toBe(chat);
		expect(scheduleAgent(state, "agent-1", "server")).toBeUndefined();
		expect(scheduleAgent(state, "agent-2", "local")).toBeUndefined();
	});

	it("runs unless this app saw it end", () => {
		expect(scheduleAgentState(chat, "working", projects)).toBe("runs");
		expect(scheduleAgentState(chat, "waiting", projects)).toBe("runs");
		// Not known is not ended.
		expect(scheduleAgentState(chat, undefined, projects)).toBe("runs");
	});

	it("can be resumed after its end while it has what Resume needs", () => {
		expect(scheduleAgentState(chat, "exited", projects)).toBe("resumable");
		// Its project is gone, so nothing resumes it.
		expect(scheduleAgentState(chat, "exited", [])).toBe("ended");
		// A terminal agent with no conversation to go back to.
		expect(scheduleAgentState(agentFixture(), "exited", projects)).toBe(
			"ended",
		);
	});

	it("is not known to have ended where this app doesn't list it", () => {
		expect(scheduleAgentState(undefined, undefined, projects)).toBe(
			"unlisted",
		);
	});
});
