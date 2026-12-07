import { expect, it } from "vitest";
import { accountsWithoutAgentRuns } from "@/lib/agents/accountAgentRuns";

const profile = (referenceId: string) => ({
	schemaVersion: 1 as const,
	providerId: "claude",
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});

it("names the accounts the backend lists no Agent run on, registered or not", () => {
	expect(
		accountsWithoutAgentRuns(
			[profile("acc-used")],
			[{ id: "acc-used" }, { id: "acc-new" }, { id: "acc-unregistered" }],
		),
	).toEqual(["acc-new", "acc-unregistered"]);
});

it("names none when the backend does not say", () => {
	expect(accountsWithoutAgentRuns(null, [{ id: "acc-new" }])).toEqual([]);
});
