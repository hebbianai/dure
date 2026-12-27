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
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { phoneServers } from "@/lib/settings/serverPhones";
import { useStore } from "@/store";
import type { AccountProfile, Agent } from "@/types";

/** The most questions the app takes names for at once. */
const MAX_NAMED = 64;

/** A server's accounts aren't this app's. */
const NOT_LISTED: readonly AccountProfile[] = [];

/** The provider and account by the names the person knows; an account of a
 *  `server` by its folder. */
export function useFolderTrustNames(
	scope: Pick<FolderTrustScope, "provider" | "account">,
	server?: string,
) {
	return folderTrustNames(
		scope,
		useStore((state) => (server ? NOT_LISTED : state.accounts)),
	);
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

type ServerLists = Parameters<typeof phoneServers>;

/** The server that backend profile `profileId` reaches, by its whole name, as
 *  the Hosts list has it. */
const serverName = (profileId: string, hosts: ServerLists[1], profiles: ServerLists[0]) =>
	phoneServers(profiles, hosts).find((it) => it.profileId === profileId)?.name ?? profileId;

export function useServerName(profileId: string | undefined): string | undefined {
	const hosts = useStore((state) => state.sshHosts);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	return profileId && serverName(profileId, hosts, profiles);
}

/** The same, the Agent that asked for the start, and the server it is on. */
export function useFolderQuestionNames(question: FolderQuestion) {
	const askedBy = useStore((state) => askerName(question, state.agents));
	const { server: profileId } = question;
	const server = useServerName(profileId);
	return { ...useFolderTrustNames(question, profileId), askedBy, server };
}

/** Names the questions for the person's own paired phones each time they are
 *  read or a name changes: the app reads them again with it. Only the main window calls it. */
export function useNameFolderQuestions(questions: readonly FolderQuestion[]): void {
	const accounts = useStore((state) => state.accounts);
	const agents = useStore((state) => state.agents);
	const hosts = useStore((state) => state.sshHosts);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	const named = useMemo(
		() =>
			JSON.stringify(
				// This computer's own first: no server's take their room.
				[...questions.filter((it) => !it.server), ...questions.filter((it) => it.server)]
					.slice(0, MAX_NAMED)
					.map((question) => ({
						operationId: question.operationId,
						...folderTrustNames(question, question.server ? NOT_LISTED : accounts),
						askedBy: askerName(question, agents),
						server: question.server && {
							id: question.server,
							name: serverName(question.server, hosts, profiles),
						},
					})),
			),
		[questions, accounts, agents, hosts, profiles],
	);
	useEffect(() => {
		// An app that serves no phones has no such command.
		nameFolderQuestions(JSON.parse(named)).catch(() => {});
	}, [questions, named]);
}
