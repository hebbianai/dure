// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { useSpaceMenuAccountsState } from "@/components/spaces/useSpacesRowsState";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";

afterEach(() => useStore.setState({ agents: [], accounts: [], projects: [] }));

it("marks the account a login registered under its folder's name is, and no other login's (#3930)", () => {
	const on = (reference_id: string) => {
		const agent = managedAgentFixture({
			provider: "claude",
			projectId: "project-1",
			executionProfile: {
				kind: "credential_reference",
				reference_id,
				credential_generation: "generation-1",
			},
		});
		useStore.setState({
			agents: [agent],
			accounts: [
				{
					id: "acc-work",
					provider: "claude",
					name: "Work",
					dir: "/accounts/claude-work",
				},
			],
			projects: [
				{
					id: "project-1",
					name: "Project",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			],
		});
		return renderHook(() => useSpaceMenuAccountsState(agent.id)).result.current
			.assigned;
	};
	expect(on("claude-work")).toBe("acc-work");
	expect(on("acc-work")).toBe("acc-work");
	expect(on("claude-team")).toBe("claude-team");
});
