import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	ownLoginRefused,
	ownLoginRefusedMessage,
} from "@/lib/agents/ownLoginRefused";
import { AGENT_BUSY_REASONS } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import {
	AGENT_LOGIN_FAILURES,
	OWN_LOGIN_REFUSALS,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";

const RETAINED = "agent_runtime_source_retained";

describe("ownLoginRefused", () => {
	it("words each way the session's own login can fail, each its own way (#2662)", () => {
		const words = AGENT_LOGIN_FAILURES.map((reason) =>
			ownLoginRefused(RETAINED, reason),
		);
		for (const [index, sentence] of words.entries()) {
			expect(sentence, AGENT_LOGIN_FAILURES[index]).toBeTruthy();
			expect(sentence, AGENT_LOGIN_FAILURES[index]).not.toMatch(/^agents\./);
		}
		expect(new Set(words).size).toBe(AGENT_LOGIN_FAILURES.length);
		expect(
			ownLoginRefused(RETAINED, "managed_provider_credential_unavailable"),
		).toBe(t("agents.runtime.keptLogin.unavailable"));
	});

	it("words a refusal of the session's own login before anything stopped as the failure it maps to", () => {
		expect(Object.keys(OWN_LOGIN_REFUSALS)).not.toHaveLength(0);
		for (const [code, failure] of Object.entries(OWN_LOGIN_REFUSALS)) {
			expect(ownLoginRefused(code, undefined), code).toBe(
				ownLoginRefused(RETAINED, failure),
			);
		}
		expect(
			ownLoginRefused(
				"provider_credential_profile_stale_generation",
				undefined,
			),
		).toBe(t("agents.runtime.keptLogin.stale"));
	});

	it("says the cause, then that nothing changed", () => {
		expect(
			ownLoginRefusedMessage(
				RETAINED,
				"codex_app_server_credential_unavailable",
			),
		).toBe(
			t("agents.runtime.sourceKeptLogin", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
		);
	});

	it("leaves every other refusal and reason to the busy and generic words", () => {
		for (const other of [
			...AGENT_BUSY_REASONS,
			"managed_provider_recovery_pending",
			"agent_runtime_repair_required",
			"toString",
			"",
			undefined,
			7,
		]) {
			expect(ownLoginRefused(RETAINED, other), String(other)).toBeUndefined();
		}
		// A login failure names the session's own login only on a kept source.
		for (const code of [
			"agent_runtime_source_busy",
			"agent_runtime_target_deferred",
			"provider_credential_profile_conflict",
			"toString",
			undefined,
		]) {
			expect(
				ownLoginRefused(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
			expect(
				ownLoginRefusedMessage(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
		}
	});
});
