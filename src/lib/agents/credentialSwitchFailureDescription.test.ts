import { describe, expect, it } from "vitest";
import {
	credentialSwitchFailureClause,
	credentialSwitchFailureDescription,
} from "@/lib/agents/credentialSwitchFailureDescription";
import { t } from "@/lib/i18n";

describe("credentialSwitchFailureDescription", () => {
	it.each([
		"agent_runtime_provider_conversation_unavailable",
		"Error: agent_runtime_provider_conversation_unavailable",
	])("explains missing conversation identity for %s", (failure) => {
		expect(credentialSwitchFailureDescription(failure)).toBe(
			t("agents.account.conversationUnavailable"),
		);
	});

	it("explains a retained source in immediate errors too", () => {
		expect(
			credentialSwitchFailureDescription(
				"Error: agent_runtime_source_retained",
			),
		).toBe(t("agents.runtime.sourceRetained"));
	});

	it("says in words that a change's wait ran out while the agent was still busy (#3902)", () => {
		expect(credentialSwitchFailureDescription("deadline_passed")).toBe(
			t("agents.runtime.waitRanOut"),
		);
	});

	it("gives the cause as a clause that the sentence around it closes", () => {
		expect(credentialSwitchFailureClause("deadline_passed")).toBe(
			t("agents.runtime.waitRanOut"),
		);
		// A cause that is a sentence gives up its period.
		const sentence = t("agents.runtime.sourceRetained");
		expect(sentence).toMatch(/[.。]$/u);
		expect(
			credentialSwitchFailureClause("Error: agent_runtime_source_retained"),
		).toBe(sentence.slice(0, -1));
		expect(credentialSwitchFailureClause(undefined)).toBe("");
	});

	it.each([
		undefined,
		"",
		"credential unavailable",
		"agent_runtime_provider_conversation_unavailable_other",
	])("preserves unknown failure %s", (failure) => {
		expect(credentialSwitchFailureDescription(failure)).toBe(failure);
	});
});
