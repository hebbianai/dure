// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";

const { useBackendLogins } = vi.hoisted(() => ({ useBackendLogins: vi.fn() }));
vi.mock("@/lib/agents/backendLoginRegistry", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useBackendLogins,
}));

import type { AccountProfile, Agent } from "@/types";
import { useAgentAccountChoices } from "./useAgentAccountChoices";

const work: AccountProfile = {
	id: "acc-work",
	provider: "codex",
	name: "work",
	dir: "/home/me/.dure/accounts/codex-work",
};
const signedOut = { signedIn: false, usage: null };
const idle = {
	registry: undefined,
	loading: false,
	failed: false,
	observing: false,
	retry: () => {},
};

it("gives an Agent on this computer what this computer's backend observed of each login, read on open (#2658)", () => {
	useBackendLogins.mockImplementation((profileId?: string) =>
		profileId === "local"
			? {
					...idle,
					registry: {
						profiles: [
							{
								schemaVersion: 1,
								providerId: "codex",
								referenceId: "acc-work",
								credentialGeneration: "generation-work",
							},
						],
						policy: null,
						logins: new Map([["generation-work", signedOut]]),
					},
				}
			: idle,
	);
	const agent = { provider: "codex" } as Agent;
	const { result } = renderHook(() =>
		useAgentAccountChoices(agent, { accounts: [work], project: undefined }, true),
	);
	expect(result.current.choices).toEqual([{ ...work, reading: signedOut }]);
	expect(result.current.backend).toBeUndefined();
	expect(useBackendLogins).toHaveBeenCalledWith("local", "codex", {
		open: true,
		observe: true,
	});
	// No remote backend's logins are read for it.
	expect(useBackendLogins).toHaveBeenCalledWith(undefined, "codex", {
		open: true,
		observe: true,
	});
});
