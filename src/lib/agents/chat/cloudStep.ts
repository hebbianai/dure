import { create } from "zustand";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import type { AgentChatDraftIdentity } from "@/lib/agents/chat/agentChatDraftTypes";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import { useStore } from "@/store";

const DAY_MS = 24 * 60 * 60 * 1000;

/** Not now, by what it was said of, for every surface of this window. */
const useNotNow = create<Record<string, number>>(() => ({}));

/** Whose step it is: one account in one project, on one backend. An agent this
 * app doesn't list stands for itself. */
export function useCloudStepOwner({
	backendProfileId,
	agentId,
}: AgentChatDraftIdentity): string {
	const agent = useStore((state) => state.agents.find(({ id }) => id === agentId));
	return JSON.stringify(
		agent
			? [backendProfileId, agent.provider, agentCredentialReferenceId(agent) ?? null, agent.projectId]
			: [backendProfileId, agentId],
	);
}

/** Whether the person is asked for the step `asks` names, and Not now, which
 * this desktop keeps for a day. */
export function useCloudStep(owner: string | null, asks: string | undefined) {
	const key = owner !== null && asks ? JSON.stringify(["cloud-step-not-now", asks, owner]) : null;
	const said = useNotNow((state) => (key === null ? undefined : state[key]));
	if (key === null) return undefined;
	// Another window may have said it since.
	const at = Math.max(said ?? 0, Number(readPresentationItem(browserLocalStorage(), key) ?? 0));
	const since = Date.now() - at;
	if (since >= 0 && since < DAY_MS) return undefined;
	return {
		notNow() {
			const now = Date.now();
			useNotNow.setState({ [key]: now });
			const storage = browserLocalStorage();
			if (storage) writePresentationItem(storage, key, String(now));
		},
	};
}
