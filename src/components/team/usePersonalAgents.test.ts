// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { onLocalAgentNames, useAgentState } from "@/components/team/usePersonalAgents";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const { agentActivity: held, agents, projects, sessionTitle, sessionCwd } = useStore.getState();

afterEach(() => {
	cleanup();
	vi.useRealTimers();
	useStore.setState({ agentActivity: held, agents, projects, sessionTitle, sessionCwd });
});

const agent = (agentId?: string): TeamPrincipal => ({
	kind: "agent",
	id: "prn-lead",
	name: "Lead",
	handle: "lead",
	owner: "prn-me",
	// What the workspace's people answer copied when it was read.
	state: "working",
	...(agentId ? { agentId } : {}),
});

describe("an agent's state in a workspace", () => {
	it("follows the app's own word on that agent, not the copy read with the people", () => {
		useStore.setState({ agentActivity: { "ag-lead": "working" } });
		const { result } = renderHook(() => useAgentState(agent("ag-lead")));
		expect(result.current).toBe("working");
		act(() => useStore.setState({ agentActivity: { "ag-lead": "exited" } }));
		expect(result.current).toBe("offline");
	});

	it("is what the workspace said of an agent this app holds no runtime of, and nothing for a person", () => {
		useStore.setState({ agentActivity: {} });
		expect(renderHook(() => useAgentState(agent("ag-elsewhere"))).result.current).toBe("working");
		expect(renderHook(() => useAgentState(agent())).result.current).toBe("working");
		const person: TeamPrincipal = { kind: "person", id: "prn-me", name: "You", handle: "you", role: "owner" };
		expect(renderHook(() => useAgentState(person)).result.current).toBeUndefined();
	});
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
