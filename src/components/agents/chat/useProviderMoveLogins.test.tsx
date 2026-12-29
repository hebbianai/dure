// @vitest-environment jsdom

import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { agentFixture } from "@/test/agentFixtures";

vi.mock("@/components/agents/useAgentAccountChoices", () => ({
	useAgentAccountChoices: () => ({
		choices: [
			{ id: "taken", name: "taken", blocked: { check: "credential_overlay_wrong_type", names: ["plugins"], more: 0 } },
			{ id: "next", name: "next" },
			{ id: "grouped", name: "grouped" },
		],
		choiceOf: () => undefined,
		inRecoveryGroup: (id: string) => id === "grouped",
	}),
}));

it("offers no login whose folder is known to be taken (#2857)", () => {
	const { result } = renderHook(() =>
		useProviderMoveLogins(agentFixture({ id: "agent-1", provider: "claude" }), {
			accounts: [],
			project: undefined,
			own: { inRecoveryGroup: () => false },
			currentCredentialId: undefined,
			permissionMode: "default",
		}),
	);
	expect(result.current.pool.map(({ id }) => id)).toEqual(["next"]);
});
