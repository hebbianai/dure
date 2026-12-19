import { describe, expect, it } from "vitest";
import { chosenAtFirst, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
import { agentFixture } from "@/test/agentFixtures";

const PROJECTS = [
	{ id: "p-here", kind: "local" as const },
	{ id: "p-server", kind: "ssh" as const },
];

const agent = (id: string, name: string, extra: Parameters<typeof agentFixture>[0] = {}) =>
	agentFixture({ id, name, projectId: "p-here", provider: "claude", ...extra });

describe("this computer's agents for the personal workspace", () => {
	it("are those of this computer's projects: one on a server runs on that server's backend", () => {
		const found = localAgents({
			agents: [agent("a-here", "here"), agent("a-there", "there", { projectId: "p-server" })],
			projects: PROJECTS,
			agentActivity: {},
		});
		expect(found.map((each) => each.id)).toEqual(["a-here"]);
	});

	it("carry their live state, whether they run, and whether another agent started them", () => {
		const [lead, worker, idle] = localAgents({
			agents: [
				agent("a-lead", "lead", { displayName: "Release lead" }),
				agent("a-worker", "worker", { runParent: { agentId: "a-lead" } }),
				agent("a-idle", "idle"),
			],
			projects: PROJECTS,
			agentActivity: { "a-lead": "connecting", "a-worker": "waiting", "a-idle": "exited" },
		});
		expect(lead).toEqual({ id: "a-lead", name: "Release lead", provider: "claude", state: "working", running: true, lead: true });
		expect(worker).toMatchObject({ state: "waiting", running: true, lead: false });
		expect(idle).toMatchObject({ state: "offline", running: false, lead: true });
	});

	it("come with the leads that run now first, chosen already, then the rest in their order", () => {
		const found = localAgents({
			agents: [
				agent("a-old", "zed"),
				agent("a-worker", "bee", { runParent: { agentId: "a-lead" } }),
				agent("a-stopped-worker", "ant", { runParent: { agentId: "a-lead" } }),
				agent("a-lead", "yak"),
				agent("a-second", "cat"),
			],
			projects: PROJECTS,
			agentActivity: { "a-worker": "working", "a-lead": "waiting", "a-second": "working" },
		});
		expect(offeredInOrder(found).map((each) => each.name)).toEqual(["cat", "yak", "bee", "zed", "ant"]);
		expect([...chosenAtFirst(found)].sort()).toEqual(["a-lead", "a-second"]);
	});
});
