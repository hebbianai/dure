// The folder card's store-wiring point (cluster wiring hook): the accounts and
// Agents its question names.
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { folderTrustNames } from "@/lib/agents/folderQuestions";
import type { FolderQuestion, FolderTrustScope } from "@/lib/ipc/dureFolderQuestions";
import { useStore } from "@/store";

/** The provider and account by the names the person knows. */
export function useFolderTrustNames(scope: Pick<FolderTrustScope, "provider" | "account">) {
	return folderTrustNames(scope, useStore((state) => state.accounts));
}

/** The same, and the Agent that asked for the start: by its ID while the app
 *  doesn't list it. */
export function useFolderQuestionNames(question: FolderQuestion) {
	const { askedBy } = question;
	const asker = useStore((state) => {
		if (!askedBy) return undefined;
		const agent = state.agents.find((candidate) =>
			askedBy.agentId ? candidate.id === askedBy.agentId : candidate.sessionId === askedBy.sessionId,
		);
		return agent ? agentDisplayName(agent) : (askedBy.agentId ?? askedBy.sessionId);
	});
	return { ...useFolderTrustNames(question), askedBy: asker };
}
