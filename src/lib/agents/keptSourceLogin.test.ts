import { describe, expect, it } from "vitest";
import { keptSourceLogin } from "@/lib/agents/keptSourceLogin";
import { t } from "@/lib/i18n";
import { AGENT_BUSY_REASONS } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import { AGENT_LOGIN_FAILURES } from "../../../cli/lib/contracts/agent-login-failures.mjs";

describe("keptSourceLogin", () => {
	it("words each way the session's own login can fail, each its own way (#2662)", () => {
		const words = AGENT_LOGIN_FAILURES.map(keptSourceLogin);
		for (const [index, sentence] of words.entries()) {
			expect(sentence, AGENT_LOGIN_FAILURES[index]).toBeTruthy();
			expect(sentence, AGENT_LOGIN_FAILURES[index]).not.toMatch(/^agents\./);
		}
		expect(new Set(words).size).toBe(AGENT_LOGIN_FAILURES.length);
		expect(keptSourceLogin("managed_provider_credential_unavailable")).toBe(
			t("agents.runtime.keptLogin.unavailable"),
		);
	});

	it("leaves every other reason to the busy and generic words", () => {
		for (const other of [
			...AGENT_BUSY_REASONS,
			"managed_provider_recovery_pending",
			"agent_runtime_repair_required",
			"toString",
			"",
			undefined,
			7,
		]) {
			expect(keptSourceLogin(other), String(other)).toBeUndefined();
		}
	});
});
