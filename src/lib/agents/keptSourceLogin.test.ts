import { describe, expect, it } from "vitest";
import {
	keptLoginMessage,
	keptSourceLogin,
} from "@/lib/agents/keptSourceLogin";
import { t } from "@/lib/i18n";
import { AGENT_BUSY_REASONS } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import { AGENT_LOGIN_FAILURES } from "../../../cli/lib/contracts/agent-login-failures.mjs";

const RETAINED = "agent_runtime_source_retained";

describe("keptSourceLogin", () => {
	it("words each way the session's own login can fail, each its own way (#2662)", () => {
		const words = AGENT_LOGIN_FAILURES.map((reason) =>
			keptSourceLogin(RETAINED, reason),
		);
		for (const [index, sentence] of words.entries()) {
			expect(sentence, AGENT_LOGIN_FAILURES[index]).toBeTruthy();
			expect(sentence, AGENT_LOGIN_FAILURES[index]).not.toMatch(/^agents\./);
		}
		expect(new Set(words).size).toBe(AGENT_LOGIN_FAILURES.length);
		expect(
			keptSourceLogin(RETAINED, "managed_provider_credential_unavailable"),
		).toBe(t("agents.runtime.keptLogin.unavailable"));
	});

	it("says the cause, then that nothing changed", () => {
		expect(
			keptLoginMessage(RETAINED, "codex_app_server_credential_unavailable"),
		).toBe(
			t("agents.runtime.sourceKeptLogin", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
		);
	});

	it("names a login only for a session the refusal kept", () => {
		for (const code of [
			"agent_runtime_source_busy",
			"agent_runtime_target_deferred",
			undefined,
		]) {
			expect(
				keptSourceLogin(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
			expect(
				keptLoginMessage(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
		}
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
			expect(keptSourceLogin(RETAINED, other), String(other)).toBeUndefined();
		}
	});
});
