// @vitest-environment jsdom

import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { agentFixture } from "@/test/agentFixtures";

const logins = vi.hoisted(() => ({ choices: [] as { id: string; name: string; blocked?: object }[] }));
vi.mock("@/components/agents/useAgentAccountChoices", () => ({
	useAgentAccountChoices: () => ({
		choices: logins.choices,
		choiceOf: () => undefined,
		inRecoveryGroup: (id: string) => id === "grouped",
	}),
}));

const taken = {
	id: "taken",
	name: "taken",
	blocked: { check: "credential_overlay_wrong_type", names: ["plugins"], more: 0 },
};

it.each([
	{ others: [{ id: "next", name: "next" }], offered: ["next"] },
	// Its person may have cleaned it since that reading: the backend looks.
	{ others: [], offered: ["taken"] },
])("passes over a login whose folder was read as taken only for another one: $offered (#2857)", ({ others, offered }) => {
	logins.choices = [taken, ...others, { id: "grouped", name: "grouped" }];
	const { result } = renderHook(() =>
		useProviderMoveLogins(agentFixture({ id: "agent-1", provider: "claude" }), {
			accounts: [],
			project: undefined,
			own: { inRecoveryGroup: () => false },
			currentCredentialId: undefined,
			permissionMode: "default",
		}),
	);
	expect(result.current.pool.map(({ id }) => id)).toEqual(offered);
});
