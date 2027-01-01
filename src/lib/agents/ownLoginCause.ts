import { t } from "@/lib/i18n";
import {
	AGENT_LOGIN_FAILURES,
	clearsBySwitchingAgain,
	ownLoginFailure,
	preparationCheck,
	resumeLoginFailure,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";

/** The words for each way the session's own login can fail, by the reason
 * code the backend kept the session with (#2662). */
const CAUSES: Readonly<Record<string, string>> = {
	managed_provider_credential_unavailable:
		"agents.runtime.keptLogin.unavailable",
	managed_provider_credential_stale: "agents.runtime.keptLogin.stale",
	codex_app_server_credential_unavailable: "agents.runtime.keptLogin.signedOut",
	codex_app_server_credential_stale: "agents.runtime.keptLogin.otherFolder",
};

/** What fixes each check of an account's folder that a login that can't be
 * used failed, by the check the backend names beside its code as
 * `reasonCheck`: the keys of the CLI's `PREPARATION_CHECK_WORDS` (#2662). */
const CHECKS: ReadonlyMap<string, string> = new Map([
	["credential_overlay_wrong_type", "agents.accountCheck.ownEntries"],
	["credential_overlay_wrong_target", "agents.accountCheck.ownEntries"],
	["credential_overlay_io", "agents.accountCheck.inspect"],
	[
		"credential_overlay_source_untrusted",
		"agents.accountCheck.sourceUntrusted",
	],
	["credential_overlay_home_unreadable", "agents.accountCheck.homeUnreadable"],
	["credential_overlay_unwritable", "agents.accountCheck.unwritable"],
	["provider_account_login_exposed", "agents.accountCheck.loginExposed"],
	["provider_account_login_untrusted", "agents.accountCheck.signInFile"],
	["provider_account_login_unreadable", "agents.accountCheck.loginUnreadable"],
	["credential_file_untrusted", "agents.accountCheck.signInFile"],
	["credential_directory_untrusted", "agents.accountCheck.folderUntrusted"],
	["credential_changeable_by_others", "agents.accountCheck.changeable"],
]);

/** What a change the backend already admitted waits on, by the check its
 * new login failed, which the backend names as `pendingCheck`: the same
 * closed list, each a sentence on the fix in place. The change keeps the
 * account it was admitted with and finishes by itself, so none says to try
 * again or to add the account again (#2662). */
const PENDING: ReadonlyMap<string, string> = new Map([
	["credential_overlay_wrong_type", "agents.accountPending.ownEntries"],
	["credential_overlay_wrong_target", "agents.accountPending.ownEntries"],
	["credential_overlay_io", "agents.accountPending.inspect"],
	[
		"credential_overlay_source_untrusted",
		"agents.accountPending.sourceUntrusted",
	],
	[
		"credential_overlay_home_unreadable",
		"agents.accountPending.homeUnreadable",
	],
	["credential_overlay_unwritable", "agents.accountPending.unwritable"],
	["provider_account_login_exposed", "agents.accountPending.loginExposed"],
	["provider_account_login_untrusted", "agents.accountPending.signInFile"],
	[
		"provider_account_login_unreadable",
		"agents.accountPending.loginUnreadable",
	],
	["credential_file_untrusted", "agents.accountPending.signInFile"],
	["credential_directory_untrusted", "agents.accountPending.folderUntrusted"],
	["credential_changeable_by_others", "agents.accountPending.changeable"],
]);

/** The words after "…is under way." (#2662): the fix of a login check the
 * backend names, else for a change still driven, the old session's stop,
 * which alone promises an end, or Dure's own next try. */
export function underWayWords(cause: {
	readonly code?: unknown;
	readonly outcome?: unknown;
	readonly details?: { readonly pendingCheck?: unknown };
}): string | undefined {
	const login =
		ownLoginFailure(cause.code) === "managed_provider_credential_unavailable"
			? PENDING.get(preparationCheck(cause.details?.pendingCheck) ?? "")
			: undefined;
	if (login) return t(login);
	if (cause.outcome !== "under_way") return undefined;
	return t(
		cause.code === "agent_runtime_stop_outcome_unknown"
			? "agents.changeUnderWay.waitsForStop"
			: "agents.changeUnderWay.keepsTrying",
	);
}

/** The words for `failure`, the failed check `check` of the account's folder
 * in place of the folder being missing when the login can't be used and the
 * check is one this app words. */
function causeOf(failure: unknown, check?: unknown): string | undefined {
	if (typeof failure !== "string" || !AGENT_LOGIN_FAILURES.includes(failure))
		return undefined;
	const words = CHECKS.get(wordedCheck(failure, check) ?? "");
	return words
		? t("agents.runtime.keptLogin.check", { check: t(words) })
		: t(CAUSES[failure]);
}

/** The check `causeOf` words for `failure`: only a login that can't be used
 * names one, and only one this app words. */
function wordedCheck(failure: string, check: unknown): string | undefined {
	const known =
		failure === "managed_provider_credential_unavailable"
			? preparationCheck(check)
			: undefined;
	return known && CHECKS.has(known) ? known : undefined;
}

/** What a failed check `check` of an account's folder means and what fixes
 * it, when it is one this app words, whoever's account it is. */
export function accountCheckWords(check: unknown): string | undefined {
	const words = CHECKS.get(preparationCheck(check) ?? "");
	return words && t(words);
}

/** What fixes each check of a parked change's login, ending in the step
 * that is next: switching again for an account switch, and resuming it
 * otherwise; for a sign-in file that can't be trusted, switching to the
 * account added again (#2662). */
const PARKED: Readonly<
	Record<"switch" | "resume", ReadonlyMap<string, string>>
> = {
	switch: new Map([
		["credential_overlay_wrong_type", "agents.parkedCheck.switch.ownEntries"],
		["credential_overlay_wrong_target", "agents.parkedCheck.switch.ownEntries"],
		["credential_overlay_io", "agents.parkedCheck.switch.inspect"],
		[
			"credential_overlay_source_untrusted",
			"agents.parkedCheck.switch.sourceUntrusted",
		],
		[
			"credential_overlay_home_unreadable",
			"agents.parkedCheck.switch.homeUnreadable",
		],
		["credential_overlay_unwritable", "agents.parkedCheck.switch.unwritable"],
		[
			"provider_account_login_exposed",
			"agents.parkedCheck.switch.loginExposed",
		],
		[
			"provider_account_login_untrusted",
			"agents.parkedCheck.switch.signInFile",
		],
		[
			"provider_account_login_unreadable",
			"agents.parkedCheck.switch.loginUnreadable",
		],
		["credential_file_untrusted", "agents.parkedCheck.switch.signInFile"],
		[
			"credential_directory_untrusted",
			"agents.parkedCheck.switch.folderUntrusted",
		],
	]),
	resume: new Map([
		["credential_overlay_wrong_type", "agents.parkedCheck.resume.ownEntries"],
		["credential_overlay_wrong_target", "agents.parkedCheck.resume.ownEntries"],
		["credential_overlay_io", "agents.parkedCheck.resume.inspect"],
		[
			"credential_overlay_source_untrusted",
			"agents.parkedCheck.resume.sourceUntrusted",
		],
		[
			"credential_overlay_home_unreadable",
			"agents.parkedCheck.resume.homeUnreadable",
		],
		["credential_overlay_unwritable", "agents.parkedCheck.resume.unwritable"],
		[
			"provider_account_login_exposed",
			"agents.parkedCheck.resume.loginExposed",
		],
		[
			"provider_account_login_untrusted",
			"agents.parkedCheck.resume.signInFile",
		],
		[
			"provider_account_login_unreadable",
			"agents.parkedCheck.resume.loginUnreadable",
		],
		["credential_file_untrusted", "agents.parkedCheck.resume.signInFile"],
		[
			"credential_directory_untrusted",
			"agents.parkedCheck.resume.folderUntrusted",
		],
	]),
};

/** Why a parked change's login can't be used, when it failed a check of
 * its account's folder that this app words: the account, when named, what
 * the check means and what fixes it, then `next`, the step that is next;
 * without one, trying again (#2662). */
export function parkedCheckWords(
	check: unknown,
	{ account, next }: { account?: string | null; next?: "switch" | "resume" },
): string | undefined {
	const words = (next ? PARKED[next] : CHECKS).get(
		preparationCheck(check) ?? "",
	);
	if (!words) return undefined;
	return account
		? t("agents.chat.runtimeRepair.checkCauseNamed", {
				account,
				check: t(words),
			})
		: t("agents.chat.runtimeRepair.checkCause", { check: t(words) });
}

/** Why a stop kept the session, when it was the session's own login: the
 * stop needed it and could not use it, so the session runs on as it was.
 * Undefined for any other refusal or reason, a busy one included, and for a
 * reason the backend says is another login's (`reasonLogin`), such as the
 * one a switch goes to, which fails with the same codes (#2662). */
export function keptLoginCause(
	code: unknown,
	reasonCode: unknown,
	reasonLogin?: unknown,
): string | undefined {
	return code === "agent_runtime_source_retained" && reasonLogin === undefined
		? causeOf(reasonCode)
		: undefined;
}

/** A kept login's whole sentence for a change that found the session running:
 * the cause, then that the session runs on as it was. */
export function keptLoginMessage(
	code: unknown,
	reasonCode: unknown,
	reasonLogin?: unknown,
): string | undefined {
	const reason = keptLoginCause(code, reasonCode, reasonLogin);
	return reason && t("agents.runtime.sourceKeptLogin", { reason });
}

/** Why a change that restarts the session on its own login, such as a
 * project move, was refused for that login: a stop that kept the session, or
 * the account registry's refusal of that login before anything stopped. Only
 * for such a change: in an account switch the same registry codes name the
 * target account. */
export function ownLoginCause(
	code: unknown,
	reasonCode: unknown,
	reasonCheck?: unknown,
): string | undefined {
	return (
		keptLoginCause(code, reasonCode) ??
		causeOf(ownLoginFailure(code), reasonCheck)
	);
}

/** A Resume refused for the session's own login, when the backend names it
 * as its reason (#2662): the failure, and its cause with choosing the
 * account again when that clears it, which reads that login anew. A Resume
 * doesn't by itself: what was added under the account may be another
 * account. A login that can't be used names the check of its account's
 * folder that failed, `reasonCheck`, when the backend names one, and
 * returns it as `check`. Undefined for any other reason, which reads as
 * before. */
export function resumeLoginRefusal(
	reasonCode: unknown,
	reasonCheck?: unknown,
): { failure: string; message: string; check?: string } | undefined {
	const failure = resumeLoginFailure(reasonCode);
	const reason = causeOf(failure, reasonCheck);
	if (!failure || !reason) return undefined;
	const check = wordedCheck(failure, reasonCheck);
	return {
		failure,
		...(check && { check }),
		message: clearsBySwitchingAgain(failure)
			? t("agents.chat.resumeLoginChanged", { reason })
			: reason,
	};
}
