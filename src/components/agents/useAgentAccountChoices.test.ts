// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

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
const usage = {
	capturedAtMs: 1,
	fiveHour: { usedPercent: 63, resetsAtMs: 2 },
	weekly: null,
	modelWeekly: [],
	otherWindows: [],
	groupWindows: [],
	quotaGroups: [],
	separateLimits: [],
	credits: null,
	resetWindows: [],
	source: null,
	usageResetsAvailable: null,
	lastCheck: null,
};
const idle = {
	registry: undefined,
	loading: false,
	failed: false,
	observing: false,
	retry: () => {},
};

const agent = { provider: "codex" } as Agent;
const observed = (reading: { signedIn: boolean | null; usage: typeof usage | null }) =>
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
						logins: new Map([["generation-work", reading]]),
					},
				}
			: idle,
	);
afterEach(() => useBackendLogins.mockReset());

it("gives an Agent on this computer only whether its backend found each login signed in, read on open (#2658)", () => {
	observed({ signedIn: false, usage });
	const { result } = renderHook(() =>
		useAgentAccountChoices(agent, { accounts: [work], project: undefined }, true),
	);
	// The numbers stay this computer's collector's.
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

it("reads an Agent on a login that goes by its folder's name as on that account, never on the default (#3901)", () => {
	useBackendLogins.mockReturnValue(idle);
	const { result } = renderHook(() =>
		useAgentAccountChoices(agent, { accounts: [work], project: undefined }, false),
	);
	// The CLI registers a login under its folder's name; the app's account for
	// that folder has its own ID.
	expect(result.current.current("codex-work")).toEqual(work);
	expect(result.current.localAccount("codex-work")).toBe(work);
	// A login no account lists is not that account, and not the default: it
	// reads by its registration's name, and is none of the choices.
	expect(result.current.current("codex-team")).toEqual({ id: "codex-team", name: "team" });
	expect(result.current.choiceOf("codex-team")).toBeUndefined();
	expect(result.current.localAccount("codex-team")).toBeUndefined();
	expect(result.current.current(null)).toBeUndefined();
});

it("keeps local signed-out state off an SSH Host without a backend while still exposing recovery groups (#2658, #4643)", () => {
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
							{
								schemaVersion: 1,
								providerId: "codex",
								referenceId: "acc-partner",
								credentialGeneration: "generation-partner",
							},
							{
								schemaVersion: 1,
								providerId: "codex",
								referenceId: "acc-other",
								credentialGeneration: "generation-other",
							},
						],
						policy: {
							schemaVersion: 1,
							providerId: "codex",
							revision: 1,
							enabled: true,
							accounts: [],
							continueAfterReset: false,
							groups: [{ name: "Client X", accounts: ["acc-work", "acc-partner"] }],
							activatedAtMs: 1,
							updatedAtMs: 1,
						},
						logins: new Map([["generation-work", signedOut]]),
					},
				}
			: idle,
	);
	const { result } = renderHook(() =>
		useAgentAccountChoices(
			agent,
			{
				accounts: [work],
				project: { id: "p", path: "/srv/p", kind: "ssh", sshHostId: "build-box" },
			},
			true,
		),
	);
	// Local signed-out state is never applied to the SSH Host's copy of a login,
	// and local logins are not observed when the menu opens.
	expect(result.current.choices).toEqual([work]);
	expect(useBackendLogins).toHaveBeenCalledWith("local", "codex", {
		open: true,
		observe: false,
	});
	// Recovery groups from the local backend still bound automatic suggestions.
	expect(result.current.inRecoveryGroup("acc-work")).toBe(true);
	expect(result.current.inRecoveryGroup("acc-other")).toBe(false);
	expect(result.current.recoveryGroupAllows("acc-work", "acc-partner")).toBe(true);
	expect(result.current.recoveryGroupAllows("acc-work", "acc-other")).toBe(false);
	expect(result.current.recoveryGroupAllows("acc-other", "acc-work")).toBe(false);
});
