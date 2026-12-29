// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from "vitest";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { localAgents, onLocalAgentNames } from "@/lib/team/personalAgents";
import { useStore } from "@/store";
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

describe("this computer's agents for the personal workspace", () => {
	it("are those of this computer's projects: one on a server runs on that server's backend", () => {
		const found = localAgents({
			agents: [agent("a-here", "here"), agent("a-there", "there", { projectId: "p-server" })],
			projects: PROJECTS,
			agentActivity: {},
			...UNTITLED,
		});
		expect(found.map((each) => each.id)).toEqual(["a-here"]);
	});

	it("carry their name, provider and current state", () => {
		const [lead, worker, idle] = localAgents({
			agents: [
				agent("a-lead", "lead", { displayName: "Release lead" }),
				agent("a-worker", "worker", { runParent: { agentId: "a-lead" } }),
				agent("a-idle", "idle"),
			],
			projects: PROJECTS,
			agentActivity: { "a-lead": "connecting", "a-worker": "waiting", "a-idle": "exited" },
			...UNTITLED,
		});
		expect(lead).toEqual({
			id: "a-lead",
			name: "Release lead",
			handle: "Release lead",
			provider: "claude",
			state: "working",
		});
		expect(worker.state).toBe("waiting");
		expect(idle.state).toBe("offline");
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

const { agentActivity: held, agents, projects, sessionTitle, sessionCwd } = useStore.getState();

afterEach(() => {
	vi.useRealTimers();
	useStore.setState({ agentActivity: held, agents, projects, sessionTitle, sessionCwd });
});

describe("this computer's agents named otherwise", () => {
	it("is told a while after a title names one of them otherwise, and not for anything else", () => {
		useStore.setState({
			projects: [{ id: "p-here", name: "here", path: "~/dev/here", kind: "local", isRepo: true }],
			agents: [
				agentFixture({
					id: "ag-named-here",
					name: "claude-resume-2",
					projectId: "p-here",
					sessionId: "session-named-here",
					worktreePath: "/repo/.worktrees/claude-resume-2",
				}),
			],
			sessionTitle: {},
			sessionCwd: {},
		});
		vi.useFakeTimers();
		const changed = vi.fn();
		const stop = onLocalAgentNames(changed, 300);
		useStore.setState({ agentActivity: { "ag-named-here": "working" } });
		useStore.setState({ sessionTitle: { "session-other": "Another pane" } });
		vi.advanceTimersByTime(1_000);
		expect(changed).not.toHaveBeenCalled();
		// Titles that come one after another are told once.
		useStore.setState({ sessionTitle: { "session-named-here": "Fix the phone login" } });
		vi.advanceTimersByTime(200);
		useStore.setState({ sessionTitle: { "session-named-here": "Fix the phone login twice" } });
		vi.advanceTimersByTime(99);
		expect(changed).not.toHaveBeenCalled();
		vi.advanceTimersByTime(1);
		expect(changed).toHaveBeenCalledTimes(1);
		// A title that comes back before it is read changed nothing.
		useStore.setState({ sessionTitle: { "session-named-here": "Something else" } });
		useStore.setState({ sessionTitle: { "session-named-here": "Fix the phone login twice" } });
		vi.advanceTimersByTime(300);
		expect(changed).toHaveBeenCalledTimes(1);
		// A provider's conversation title, kept outside the store, comes
		// before the terminal's.
		publishConversationTitle("ag-named-here", "Phone login done");
		vi.advanceTimersByTime(300);
		expect(changed).toHaveBeenCalledTimes(2);
		useStore.setState({ sessionTitle: { "session-named-here": "Later" } });
		publishConversationTitle("ag-named-here", "Later still");
		stop();
		vi.advanceTimersByTime(1_000);
		expect(changed).toHaveBeenCalledTimes(2);
	});
});
