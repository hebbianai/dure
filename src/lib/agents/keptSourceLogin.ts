import { t } from "@/lib/i18n";
import { AGENT_LOGIN_FAILURES } from "../../../cli/lib/contracts/agent-login-failures.mjs";

/** The words for each way the session's own login can fail, by the reason
 * code the backend kept the session with (#2662). */
const CAUSES: Readonly<Record<string, string>> = {
	managed_provider_credential_unavailable:
		"agents.runtime.keptLogin.unavailable",
	managed_provider_credential_stale: "agents.runtime.keptLogin.stale",
	codex_app_server_credential_unavailable: "agents.runtime.keptLogin.signedOut",
	codex_app_server_credential_stale: "agents.runtime.keptLogin.otherFolder",
};

/** Why a refusal kept the session, when it was the session's own login: the
 * stop needed it and could not use it, so the agent runs on as it was.
 * Undefined for any other refusal or reason, a busy one included. */
export function keptSourceLogin(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	return code === "agent_runtime_source_retained" &&
		typeof reasonCode === "string" &&
		AGENT_LOGIN_FAILURES.includes(reasonCode)
		? t(CAUSES[reasonCode])
		: undefined;
}

/** The whole sentence for such a refusal: the cause, then that nothing
 * changed. Undefined for any other. */
export function keptLoginMessage(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	const reason = keptSourceLogin(code, reasonCode);
	return reason && t("agents.runtime.sourceKeptLogin", { reason });
}
