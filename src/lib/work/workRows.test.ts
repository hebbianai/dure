import { describe, expect, it } from "vitest";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { type WorkListAgent, workListAgents, workRowName } from "@/lib/work/workRows";
import type { Agent } from "@/types";

const app = (id: string, more: Partial<Agent> = {}) => ({ id, ...more }) as Agent;

describe("workListAgents", () => {
	it("reads each agent's place in the list from the relations, the needs-person map and its state", () => {
		const agents = [app("lead"), app("worker"), app("gone"), app("new")];
		const listed = workListAgents(agents, {
			relations: {
				managerOf: (id) => (id === "worker" ? "lead" : undefined),
				managedBy: (id) => (id === "lead" ? ["worker"] : []),
			},
			needsPerson: new Set(["worker"]),
			displayStates: { lead: "working", worker: "input", gone: "exited", new: "unknown" },
			activityTimes: new Map([["lead", 50]]),
		});
		expect(listed.map(({ app: _app, ...rest }) => rest)).toEqual([
			{ id: "lead", profile: "local", managed: false, leads: true, needsPerson: false, session: "live", activityAt: 50 },
			{ id: "worker", profile: "local", managed: true, leads: false, needsPerson: true, session: "live" },
			{ id: "gone", profile: "local", managed: false, leads: false, needsPerson: false, session: "ended" },
			// Not reached yet is not ended.
			{ id: "new", profile: "local", managed: false, leads: false, needsPerson: false, session: "unreached" },
		]);
		expect(listed[0].app).toBe(agents[0]);
	});
});

describe("workRowName", () => {
	const row = (party: { name?: string; agentId?: string }): WorkConversationRow<WorkListAgent> => ({
		key: "k",
		waits: false,
		direct: {
			conversation: "dm",
			kind: "dm",
			with: [
				{ principal: "p-person", kind: "person" },
				{ principal: "p-agent", kind: "agent", ...party },
			],
			newest: { seq: 1, atMs: 1, author: "p-agent", text: "", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			key: "local dm",
			source: { profile: "local" },
			notSent: false,
		},
	});

	it("calls a row by the app's title for its agent, else by its conversation's name for it", () => {
		expect(workRowName(row({ name: "reviewer", agentId: "a1" }), "Review the menu")).toBe("Review the menu");
		expect(workRowName(row({ name: "reviewer", agentId: "a1" }), undefined)).toBe("reviewer");
		expect(workRowName(row({ agentId: "a1" }), undefined)).toBe("a1");
		expect(workRowName(undefined, undefined)).toBe("");
	});
});
