import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentTitle } from "@/lib/agents/agentTitle";
import { useChatMessageJumpStore } from "@/lib/agents/chat/chatMessageJumpStore";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { t } from "@/lib/i18n";
import {
	type DureBackendProfileSummary,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import {
	chatMessageAgentKey,
	chatMessageSearchAccountScopeKey,
	planChatMessageSearch,
} from "@/lib/search/chatMessageSearch";
import { useChatMessageSearchStore } from "@/lib/search/chatMessageSearchStore";
import { personalSpace } from "@/lib/team/personalSpace";
import { useStore } from "@/store";

/** Store-coupled planner for Chat retained message search: computes the
 * current account scope, drops cached results whenever the account changes,
 * and builds the per-backend search plan with agent/project/computer names. */
export function useChatMessageSearch(open: boolean) {
	const state = useStore(
		useShallow((current) => ({
			agents: current.agents,
			projects: current.projects,
			sshHosts: current.sshHosts,
			accounts: current.accounts,
			activeAccounts: current.activeAccounts,
			sessionTitle: current.sessionTitle,
			sessionCwd: current.sessionCwd,
		})),
	);
	const personal = useSyncExternalStore(
		personalSpace.subscribe,
		personalSpace.getSnapshot,
	);
	const titleRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const [backendProfiles, setBackendProfiles] = useState<
		readonly DureBackendProfileSummary[]
	>([]);

	useEffect(() => {
		if (!open) return;
		let current = true;
		void listDureBackendProfilesIfAny()
			.then((profiles) => {
				if (current) setBackendProfiles(profiles);
			})
			.catch(() => {
				if (current) setBackendProfiles([]);
			});
		return () => {
			current = false;
		};
	}, [open]);

	const accountScopeKey = useMemo(
		() =>
			chatMessageSearchAccountScopeKey({
				accounts: state.accounts,
				activeAccounts: state.activeAccounts,
				personalWorkspace: personal?.workspace ?? null,
			}),
		[state.accounts, state.activeAccounts, personal?.workspace],
	);

	// Account switches invalidate saved search results and any pending jump
	// immediately so a previous account's messages never appear in the next view.
	useEffect(() => {
		useChatMessageSearchStore.getState().reconcileAccountScope(accountScopeKey);
		useChatMessageJumpStore.getState().reconcileAccountScope(accountScopeKey);
	}, [accountScopeKey]);

	const plan = useMemo(() => {
		void titleRevision;
		const agentTitles = new Map<string, string>(
			state.agents.map((agent) => [
				chatMessageAgentKey(agentBackendProfileId(agent), agent.id),
				agentTitle(agent, state),
			]),
		);
		return planChatMessageSearch({
			agents: state.agents,
			projects: state.projects,
			sshHosts: state.sshHosts,
			backendProfiles,
			accounts: state.accounts,
			agentTitles,
			localComputerLabel: t("common.backend.thisComputer"),
		});
	}, [state, backendProfiles, titleRevision]);

	return { plan, accountScopeKey };
}
