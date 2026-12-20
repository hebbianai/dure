import { describe, expect, it } from "vitest";
import {
	keptLoginCause,
	keptLoginMessage,
	ownLoginCause,
} from "@/lib/agents/ownLoginCause";
import { t } from "@/lib/i18n";
import { AGENT_BUSY_REASONS } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import {
	AGENT_LOGIN_FAILURES,
	OWN_LOGIN_REFUSALS,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";

const RETAINED = "agent_runtime_source_retained";

describe("keptLoginCause", () => {
	it("words each way the session's own login can fail, each its own way (#2662)", () => {
		const words = AGENT_LOGIN_FAILURES.map((reason) =>
			keptLoginCause(RETAINED, reason),
		);
		for (const [index, sentence] of words.entries()) {
			expect(sentence, AGENT_LOGIN_FAILURES[index]).toBeTruthy();
			expect(sentence, AGENT_LOGIN_FAILURES[index]).not.toMatch(/^agents\./);
		}
		expect(new Set(words).size).toBe(AGENT_LOGIN_FAILURES.length);
		expect(
			keptLoginCause(RETAINED, "managed_provider_credential_unavailable"),
		).toBe(t("agents.runtime.keptLogin.unavailable"));
	});

	it("says the cause, then that the session runs on as it was", () => {
		expect(
			keptLoginMessage(RETAINED, "codex_app_server_credential_unavailable"),
		).toBe(
			t("agents.runtime.sourceKeptLogin", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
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
			expect(keptLoginCause(RETAINED, other), String(other)).toBeUndefined();
		}
	});

	it("names a login only for a session a stop kept", () => {
		// In an account switch the registry's codes name the target account.
		for (const code of [
			...Object.keys(OWN_LOGIN_REFUSALS),
			"agent_runtime_source_busy",
			"agent_runtime_target_deferred",
			"toString",
			undefined,
		]) {
			expect(
				keptLoginCause(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
			expect(
				keptLoginMessage(code, "managed_provider_credential_stale"),
				String(code),
			).toBeUndefined();
		}
	});
});

describe("ownLoginCause", () => {
	it("words the registry's refusal of the session's own login as the failure it maps to (#2662)", () => {
		expect(Object.keys(OWN_LOGIN_REFUSALS)).not.toHaveLength(0);
		for (const [code, failure] of Object.entries(OWN_LOGIN_REFUSALS)) {
			expect(ownLoginCause(code, undefined), code).toBe(
				keptLoginCause(RETAINED, failure),
			);
		}
		expect(
			ownLoginCause("provider_credential_profile_stale_generation", undefined),
		).toBe(t("agents.runtime.keptLogin.stale"));
	});

	it("also words a kept source, and nothing else", () => {
		expect(ownLoginCause(RETAINED, "managed_provider_credential_stale")).toBe(
			t("agents.runtime.keptLogin.stale"),
		);
		for (const code of [
			"provider_credential_profile_conflict",
			"agent_runtime_source_busy",
			"toString",
			undefined,
		]) {
			expect(ownLoginCause(code, undefined), String(code)).toBeUndefined();
		}
	});
});
