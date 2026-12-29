// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { agentFixture } from "@/test/agentFixtures";

const login = (id: string) => ({ id, name: id, provider: "codex", dir: `/fixture/${id}` });
vi.mock("@/components/agents/useAgentAccountChoices", () => ({
	useAgentAccountChoices: () => ({
		choices: [
			{ ...login("taken"), blocked: { check: "credential_overlay_wrong_type", names: ["plugins"], more: 0 } },
			login("next"),
			login("spare"),
			login("grouped"),
		],
		choiceOf: () => undefined,
		inRecoveryGroup: (id: string) => id === "grouped",
	}),
}));

it("offers no login whose folder is known to be taken, nor one the backend refused (#2857)", () => {
	const chat = agentFixture({ id: "agent-1", provider: "claude" });
	const { result, rerender } = renderHook(
		({ agent }) =>
			useProviderMoveLogins(agent, {
				accounts: [],
				project: undefined,
				own: { inRecoveryGroup: () => false },
				currentCredentialId: undefined,
				permissionMode: "default",
			}),
		{ initialProps: { agent: chat } },
	);
	const ids = () => result.current.pool.map(({ id }) => id);
	expect(ids()).toEqual(["next", "spare"]);
	act(() => result.current.skip("next"));
	expect(ids()).toEqual(["spare"]);
	// What one agent's move met says nothing of another's.
	rerender({ agent: { ...chat, id: "agent-2" } });
	expect(ids()).toEqual(["next", "spare"]);
});
