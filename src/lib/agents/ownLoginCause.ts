import { t } from "@/lib/i18n";
import {
	AGENT_LOGIN_FAILURES,
	clearsBySwitchingAgain,
	ownLoginFailure,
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

const causeOf = (failure: unknown): string | undefined =>
	typeof failure === "string" && AGENT_LOGIN_FAILURES.includes(failure)
		? t(CAUSES[failure])
		: undefined;

/** Why a stop kept the session, when it was the session's own login: the
 * stop needed it and could not use it, so the session runs on as it was.
 * Undefined for any other refusal or reason, a busy one included. */
export function keptLoginCause(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	return code === "agent_runtime_source_retained"
		? causeOf(reasonCode)
		: undefined;
}

/** A kept login's whole sentence for a change that found the session running:
 * the cause, then that the session runs on as it was. */
export function keptLoginMessage(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	const reason = keptLoginCause(code, reasonCode);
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
): string | undefined {
	return keptLoginCause(code, reasonCode) ?? causeOf(ownLoginFailure(code));
}

/** A Resume refused for the session's own login, when the backend names it
 * as its reason (#2662): the cause, and whether choosing its account again
 * clears it, which reads that login anew. A Resume doesn't by itself: what
 * was added under the account may be another account. Undefined for any
 * other reason, which reads as before. */
export function resumeLoginRefusal(
	reasonCode: unknown,
): { message: string; choosesAccountAgain: boolean } | undefined {
	const failure = resumeLoginFailure(reasonCode);
	const reason = causeOf(failure);
	if (!reason) return undefined;
	const choosesAccountAgain = clearsBySwitchingAgain(failure);
	return {
		message: choosesAccountAgain
			? t("agents.chat.resumeLoginChanged", { reason })
			: reason,
		choosesAccountAgain,
	};
}
