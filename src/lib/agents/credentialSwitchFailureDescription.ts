import { accountSwitchFailureSentence } from "@/lib/agents/accountSwitchFailure";
import { t } from "@/lib/i18n";

/** Immediate errors may have an Error prefix; deferred errors carry the code. */
export function credentialSwitchFailureDescription(
	failure: string | undefined,
): string | undefined {
	if (!failure) return failure;
	// A change that waited for the agent's rest ended at its deadline (#3902).
	if (failure === "deadline_passed") {
		return t("agents.runtime.waitRanOut");
	}
	if (/\bagent_runtime_provider_conversation_unavailable\b/.test(failure)) {
		return t("agents.account.conversationUnavailable");
	}
	if (/\bagent_runtime_source_retained\b/.test(failure)) {
		return t("agents.runtime.sourceRetained");
	}
	return accountSwitchFailureSentence(failure) ?? failure;
}

/** The cause as a clause, for a sentence that closes it itself: "Couldn't
 * apply the settings: {error}." A cause that is a sentence gives up its
 * period. */
export function credentialSwitchFailureClause(
	failure: string | undefined,
): string {
	return (credentialSwitchFailureDescription(failure) ?? "").replace(
		/[.。]\s*$/u,
		"",
	);
}
