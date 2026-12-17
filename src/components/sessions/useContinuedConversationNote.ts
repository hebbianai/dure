import { useEffect, useRef } from "react";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { t } from "@/lib/i18n";
import {
	dismissContinuedConversation,
	useContinuedConversationNotes,
} from "@/lib/sessions/recovery/continuedConversationNotes";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What a surface that switched to this Agent by itself says about it: the
 * account it goes on with. It stays until a person dismisses it or the Agent
 * takes its next turn. */
export function useContinuedConversationNote(agent: Agent): string | undefined {
	const noted = useContinuedConversationNotes(({ agentIds }) =>
		agentIds.has(agent.id),
	);
	const working = useStore(
		(state) =>
			state.sessionAgentRuntimeState[agent.sessionId]?.activity === "working",
	);
	const accountId = agentCredentialReferenceId(agent);
	const account = useStore((state) =>
		accountId
			? state.accounts.find(({ id }) => id === accountId)?.name
			: undefined,
	);
	// A turn that already ran when the surface switched says nothing about
	// whether the person has seen the note.
	const wasWorking = useRef(working);
	useEffect(() => {
		if (noted && working && !wasWorking.current) {
			dismissContinuedConversation(agent.id);
		}
		wasWorking.current = working;
	}, [agent.id, noted, working]);
	if (!noted) return undefined;
	return account
		? t("sessions.continued.onAccount", { account })
		: t("sessions.continued.onDefaultAccount");
}
