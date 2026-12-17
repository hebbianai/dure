import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { t } from "@/lib/i18n";
import { useContinuedConversationNotes } from "@/lib/sessions/recovery/continuedConversationNotes";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What a surface that switched to this Agent by itself says about it: the
 * account it goes on with. */
export function useContinuedConversationNote(agent: Agent): string | undefined {
	const noted = useContinuedConversationNotes(({ agentIds }) =>
		agentIds.has(agent.id),
	);
	const accountId = agentCredentialReferenceId(agent);
	const account = useStore((state) =>
		accountId
			? state.accounts.find(({ id }) => id === accountId)?.name
			: undefined,
	);
	if (!noted) return undefined;
	return account
		? t("sessions.continued.onAccount", { account })
		: t("sessions.continued.onDefaultAccount");
}
