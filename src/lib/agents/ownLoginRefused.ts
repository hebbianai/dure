import { t } from "@/lib/i18n";
import {
	AGENT_LOGIN_FAILURES,
	ownLoginRefusal,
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

/** Why the backend refused a change and left the session as it was, when the
 * session's own login was the cause: a stop that needed it kept the session
 * (`details.reasonCode`), or a change that restarts the session on it found
 * it unusable before anything stopped (`code`). Undefined for any other
 * refusal or reason, a busy one included. */
export function ownLoginRefused(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	const failure =
		code === "agent_runtime_source_retained"
			? reasonCode
			: ownLoginRefusal(code);
	return typeof failure === "string" && AGENT_LOGIN_FAILURES.includes(failure)
		? t(CAUSES[failure])
		: undefined;
}

/** The whole sentence for such a refusal: the cause, then that nothing
 * changed. Undefined for any other. */
export function ownLoginRefusedMessage(
	code: unknown,
	reasonCode: unknown,
): string | undefined {
	const reason = ownLoginRefused(code, reasonCode);
	return reason && t("agents.runtime.sourceKeptLogin", { reason });
}
