// The folder card's store-wiring point (cluster wiring hook): the accounts and
// Agents its question names, on the card and on the person's phones.
import { useEffect, useMemo } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { folderTrustNames } from "@/lib/agents/folderQuestions";
import {
	type FolderQuestion,
	type FolderTrustScope,
	nameFolderQuestions,
} from "@/lib/ipc/dureFolderQuestions";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The most questions the app takes names for at once. */
const MAX_NAMED = 64;

/** The provider and account by the names the person knows. */
export function useFolderTrustNames(scope: Pick<FolderTrustScope, "provider" | "account">) {
	return folderTrustNames(scope, useStore((state) => state.accounts));
}

/** The Agent that asked for the start: by its ID while the app doesn't list
 *  it. */
function askerName({ askedBy }: FolderQuestion, agents: readonly Agent[]): string | undefined {
	if (!askedBy) return undefined;
	const agent = agents.find((candidate) =>
		askedBy.agentId ? candidate.id === askedBy.agentId : candidate.sessionId === askedBy.sessionId,
	);
	return agent ? agentDisplayName(agent) : (askedBy.agentId ?? askedBy.sessionId);
}

/** The same, and the Agent that asked for the start. */
export function useFolderQuestionNames(question: FolderQuestion) {
	const askedBy = useStore((state) => askerName(question, state.agents));
	return { ...useFolderTrustNames(question), askedBy };
}

/** Names the questions for the person's own paired phones each time they are
 *  read or a name changes: the app reads them again with it. Only the main window calls it. */
export function useNameFolderQuestions(questions: readonly FolderQuestion[]): void {
	const accounts = useStore((state) => state.accounts);
	const agents = useStore((state) => state.agents);
	const named = useMemo(
		() =>
			JSON.stringify(
				questions.slice(0, MAX_NAMED).map((question) => ({
					operationId: question.operationId,
					...folderTrustNames(question, accounts),
					askedBy: askerName(question, agents),
				})),
			),
		[questions, accounts, agents],
	);
	useEffect(() => {
		// An app that serves no phones has no such command.
		nameFolderQuestions(JSON.parse(named)).catch(() => {});
	}, [questions, named]);
}
