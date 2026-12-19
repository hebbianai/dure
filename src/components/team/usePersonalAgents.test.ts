// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { useAgentState } from "@/components/team/usePersonalAgents";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { useStore } from "@/store";

const held = useStore.getState().agentActivity;

afterEach(() => {
	cleanup();
	useStore.setState({ agentActivity: held });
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
