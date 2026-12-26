import { describe, expect, it, onTestFinished } from "vitest";
import {
	keptLoginCause,
	keptLoginMessage,
	ownLoginCause,
	underWayWords,
	resumeLoginRefusal,
} from "@/lib/agents/ownLoginCause";
import { currentLang, setLang, t } from "@/lib/i18n";
import { AGENT_BUSY_REASONS } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import {
	AGENT_LOGIN_FAILURES,
	OWN_LOGIN_REFUSALS,
	PREPARATION_CHECK_WORDS,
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

// A login that can't be used names the check of its account's folder that
// failed beside its code; the app words the checks the CLI does (#2662).
describe("a failed check of the account's folder", () => {
	const UNAVAILABLE = "provider_credential_profile_unavailable";
	const checks = Object.keys(PREPARATION_CHECK_WORDS);

	it("words each check the CLI words, in place of the folder being missing", () => {
		expect(checks).toHaveLength(11);
		const words = checks.map((check) =>
			ownLoginCause(UNAVAILABLE, undefined, check),
		);
		for (const [index, sentence] of words.entries()) {
			const check = checks[index];
			expect(sentence, check).toBeTruthy();
			expect(sentence, check).not.toMatch(/agents\./);
			expect(sentence, check).not.toBe(
				t("agents.runtime.keptLogin.unavailable"),
			);
			expect(sentence, check).not.toContain(check);
			expect(
				resumeLoginRefusal("claude_conversation_credential_unavailable", check)
					?.message,
				check,
			).toBe(sentence);
		}
		// The folder's own entries are one cause, whatever their kind, and so
		// is a sign-in that isn't private, with one fix.
		expect(new Set(words).size).toBe(checks.length - 2);
		for (const linked of [
			"provider_account_login_untrusted",
			"credential_file_untrusted",
		]) {
			expect(ownLoginCause(UNAVAILABLE, undefined, linked), linked).toBe(
				t("agents.runtime.keptLogin.check", {
					check: t("agents.accountCheck.signInFile"),
				}),
			);
			expect(
				resumeLoginRefusal("managed_provider_credential_unavailable", linked)
					?.check,
				linked,
			).toBe(linked);
		}
		// No check named, none returned.
		expect(
			resumeLoginRefusal("managed_provider_credential_unavailable", "toString"),
		).not.toHaveProperty("check");
	});

	it("reads a check it doesn't know, or another failure's, as before", () => {
		for (const other of [
			"provider_account_login_v9",
			"toString",
			"",
			7,
			undefined,
		]) {
			expect(ownLoginCause(UNAVAILABLE, undefined, other), String(other)).toBe(
				t("agents.runtime.keptLogin.unavailable"),
			);
		}
		const linked = "provider_account_login_untrusted";
		expect(
			ownLoginCause(
				"provider_credential_profile_stale_generation",
				undefined,
				linked,
			),
		).toBe(t("agents.runtime.keptLogin.stale"));
		expect(
			resumeLoginRefusal("codex_app_server_credential_unavailable", linked)
				?.message,
		).toBe(t("agents.runtime.keptLogin.signedOut"));
		// A kept session names no check: its stop's reason has none, so a check
		// beside it is not read.
		expect(
			ownLoginCause(
				RETAINED,
				"managed_provider_credential_unavailable",
				linked,
			),
		).toBe(t("agents.runtime.keptLogin.unavailable"));
	});
});

// A change the backend already admitted names the check its new login waits
// on as `pendingCheck`: the same closed list, each a sentence on the fix in
// place, as the change keeps its account (#2662).
describe("a check an admitted change waits on", () => {
	const UNAVAILABLE = "provider_credential_profile_unavailable";
	const checks = Object.keys(PREPARATION_CHECK_WORDS);
	const pendingLoginWords = (code: string, pendingCheck: unknown) =>
		underWayWords({ code, details: { pendingCheck } });

	it("words each check the CLI words, and only for a login that can't be used", () => {
		// The words are read in English, where "try again" is spelt so.
		const lang = currentLang();
		setLang("en");
		onTestFinished(() => setLang(lang));
		const words = checks.map((check) => pendingLoginWords(UNAVAILABLE, check));
		for (const [index, sentence] of words.entries()) {
			const check = checks[index];
			expect(sentence, check).toBeTruthy();
			expect(sentence, check).not.toMatch(/agents\./);
			expect(sentence, check).not.toContain(check);
			expect(sentence, check).not.toMatch(/try again|different name/u);
		}
		// The folder's own entries are one fix, whatever their kind, and so is
		// a sign-in that isn't private.
		expect(new Set(words).size).toBe(checks.length - 2);
		expect(pendingLoginWords(UNAVAILABLE, "credential_file_untrusted")).toBe(
			t("agents.accountPending.signInFile"),
		);
		for (const other of ["credential_v9", "toString", "", undefined, 7]) {
			expect(
				pendingLoginWords(UNAVAILABLE, other),
				String(other),
			).toBeUndefined();
		}
		expect(
			pendingLoginWords(
				"provider_credential_profile_stale_generation",
				"credential_file_untrusted",
			),
		).toBeUndefined();
	});

	it("says what a change still driven after its error waits on, and promises an end only after a stop (#2662)", () => {
		const underWay = (code: string, details?: { pendingCheck?: unknown }) =>
			underWayWords({
				code,
				outcome: "under_way",
				...(details && { details }),
			});
		expect(underWay("agent_runtime_stop_outcome_unknown")).toBe(
			t("agents.changeUnderWay.waitsForStop"),
		);
		for (const code of [
			"agent_runtime_stop_failed",
			"hmux_managed_rehost_retry_required",
			"backend_request_deadline_exceeded",
		])
			expect(underWay(code), code).toBe(t("agents.changeUnderWay.keepsTrying"));
		// The login check a person fixes says that fix.
		expect(
			underWay(UNAVAILABLE, { pendingCheck: "credential_file_untrusted" }),
		).toBe(t("agents.accountPending.signInFile"));
		// A change the read didn't find driven says nothing new.
		for (const outcome of [undefined, "unconfirmed", "unknown"])
			expect(
				underWayWords({ code: "agent_runtime_stop_outcome_unknown", outcome }),
				String(outcome),
			).toBeUndefined();
	});
});
