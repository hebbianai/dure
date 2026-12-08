import { expect, it } from "vitest";
import { accountsWithoutAgentRuns } from "@/lib/agents/accountAgentRuns";

const profile = (referenceId: string) => ({
	schemaVersion: 1 as const,
	providerId: "claude",
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});

it("names the accounts the backend lists no Agent run on, registered or not", () => {
	expect([
		...accountsWithoutAgentRuns(
			[{ providerId: "claude", agentRan: [profile("acc-used")] }],
			[
				{ id: "acc-used", provider: "claude" },
				{ id: "acc-new", provider: "claude" },
				{ id: "acc-unregistered", provider: "claude" },
			],
		),
	]).toEqual(["acc-new", "acc-unregistered"]);
});

it("names none for a provider the backend does not say or was not read", () => {
	expect([
		...accountsWithoutAgentRuns(
			// A backend that predates the list says nothing.
			[{ providerId: "claude", agentRan: null }],
			[
				{ id: "acc-new", provider: "claude" },
				{ id: "acc-codex", provider: "codex" },
			],
		),
	]).toEqual([]);
});
