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

/** The most questions the app takes names for at once, and a phone is shown of
 *  this computer. */
const MAX_NAMED = 64;
const MAX_SHOWN = 16;

/** The questions to name: this computer's own, then the servers' in turn, so that
 *  one server's many hide none of another's. */
function inTurn(questions: readonly FolderQuestion[]): FolderQuestion[] {
	const own = questions.filter(({ server }) => !server).slice(0, MAX_SHOWN);
	const turns = new Map<string, number>();
	const theirs = questions.flatMap((question) => {
		if (!question.server) return [];
		const turn = turns.get(question.server) ?? 0;
		turns.set(question.server, turn + 1);
		return [{ question, turn }];
	});
	theirs.sort((a, b) => a.turn - b.turn);
	return [...own, ...theirs.map(({ question }) => question)].slice(0, MAX_NAMED);
}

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

/** Whether the app knows that this Agent runs elsewhere than on `server`. */
function isElsewhere({ runtimeBinding: binding }: Agent, server: string): boolean {
	if (binding?.runtime !== "hmux_managed_v1") return false;
	const profile = binding.backendProfileId ?? (binding.source === "local" ? "local" : server);
	return profile !== server;
}

/** The Agent that asked for the start: by its ID while the app doesn't list
 *  it. What a server says names no Agent that runs elsewhere. */
function askerName(
	{ askedBy, server }: FolderQuestion,
	agents: readonly Agent[],
): string | undefined {
	if (!askedBy) return undefined;
	const there = server ? agents.filter((agent) => !isElsewhere(agent, server)) : agents;
	const agent = there.find((candidate) =>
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
				inTurn(questions).map((question) => ({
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
