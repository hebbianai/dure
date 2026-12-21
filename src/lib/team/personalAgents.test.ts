import { describe, expect, it } from "vitest";
import { chosenAtFirst, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
import { agentFixture } from "@/test/agentFixtures";

const PROJECTS = [
	{ id: "p-here", kind: "local" as const },
	{ id: "p-server", kind: "ssh" as const },
];

// Each in a worktree named as it is, as Dure makes them.
const agent = (id: string, name: string, extra: Parameters<typeof agentFixture>[0] = {}) =>
	agentFixture({
		id,
		name,
		projectId: "p-here",
		provider: "claude",
		sessionId: `session-${id}`,
		worktreePath: `/repo/.worktrees/${name}`,
		...extra,
	});

/** No terminal titled, and none of its directories known. */
const UNTITLED = { sessionTitle: {}, sessionCwd: {} };

/** Who manages whom, as the app's relation facts would say: each manager's
 * agents. */
const managing = (managers: Record<string, readonly string[]> = {}) => ({
	managedBy: (id: string) => managers[id] ?? [],
});

describe("this computer's agents for the personal workspace", () => {
	it("are those of this computer's projects: one on a server runs on that server's backend", () => {
		const found = localAgents({
			agents: [agent("a-here", "here"), agent("a-there", "there", { projectId: "p-server" })],
			projects: PROJECTS,
			agentActivity: {},
			relations: managing(),
			...UNTITLED,
		});
		expect(found.map((each) => each.id)).toEqual(["a-here"]);
	});

	it("carry their live state, whether they run, and whether other agents have them as their manager", () => {
		const [lead, worker, idle] = localAgents({
			agents: [
				agent("a-lead", "lead", { displayName: "Release lead" }),
				agent("a-worker", "worker", { runParent: { agentId: "a-lead" } }),
				agent("a-idle", "idle"),
			],
			projects: PROJECTS,
			agentActivity: { "a-lead": "connecting", "a-worker": "waiting", "a-idle": "exited" },
			relations: managing({ "a-lead": ["a-worker"] }),
			...UNTITLED,
		});
		expect(lead).toEqual({
			id: "a-lead",
			name: "Release lead",
			handle: "Release lead",
			provider: "claude",
			state: "working",
			running: true,
			lead: true,
		});
		expect(worker).toMatchObject({ state: "waiting", running: true, lead: false });
		// Started by a person, and nobody's manager: no lead.
		expect(idle).toMatchObject({ state: "offline", running: false, lead: false });
	});

	it("come with the leads that run now first, chosen already, then the others that run, then the rest", () => {
		const found = localAgents({
			agents: [
				agent("a-old", "zed"),
				agent("a-worker", "bee", { runParent: { agentId: "a-lead" } }),
				agent("a-stopped-lead", "ant"),
				agent("a-lead", "yak"),
				agent("a-second", "cat"),
			],
			projects: PROJECTS,
			agentActivity: { "a-worker": "working", "a-lead": "waiting", "a-second": "working" },
			relations: managing({ "a-lead": ["a-worker"], "a-stopped-lead": ["a-old"] }),
			...UNTITLED,
		});
		expect(offeredInOrder(found).map((each) => each.name)).toEqual(["yak", "bee", "cat", "ant", "zed"]);
		expect([...chosenAtFirst(found)]).toEqual(["a-lead"]);
	});

	it("come with nobody chosen when no lead runs", () => {
		const found = localAgents({
			agents: [agent("a-one", "one"), agent("a-two", "two")],
			projects: PROJECTS,
			agentActivity: { "a-one": "working", "a-two": "waiting" },
			relations: managing(),
			...UNTITLED,
		});
		expect(chosenAtFirst(found).size).toBe(0);
	});

	it("are named as their panes name them, and keep the handle of the name the app gave them", () => {
		const facts = {
			agents: [
				agent("a-titled", "claude-resume-2"),
				agent("a-renamed", "claude-resume-3", { displayName: "Phone messages" }),
				agent("a-run", "work-555", { runParent: { agentId: "a-lead" } }),
				agent("a-new", "codex-7"),
			],
			projects: PROJECTS,
			agentActivity: {},
			relations: managing(),
			sessionTitle: {
				"session-a-titled": "Fix the phone login",
				"session-a-renamed": "Something it works on",
				"session-a-run": "Its terminal",
			},
			sessionCwd: {},
		};
		expect(localAgents(facts).map(({ name, handle }) => [name, handle])).toEqual([
			// Its conversation's title, as its pane shows it: never the name
			// Dure made up, which stays its handle.
			["Fix the phone login", "claude-resume-2"],
			// The name a person gave, then the Run's, come before any title.
			["Phone messages", "Phone messages"],
			["work-555", "work-555"],
			// Nothing titled yet: its worktree's name, which is the one Dure made up.
			["codex-7", "codex-7"],
		]);
	});
});
