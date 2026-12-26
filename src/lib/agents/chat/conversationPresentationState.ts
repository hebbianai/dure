import { canResumeCloud } from "../../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import { sanitizeSessionTitle } from "@/lib/sessions/sessionTitle";

/** Shared provider presentation for headers and Spaces. Structured timelines
 * contribute titles; exact native snapshots contribute titles and activity.
 * No pane owns a filesystem reader or an independent activity registry. */

interface ConversationPresentation {
	title?: string;
	conversationId?: string;
	activityAt?: number;
	/** What the agent was last told, on one line. */
	prompt?: string;
	/** Observed execution place when a structured chat session runs in the cloud. */
	place?: "cloud";
	missingCloudThread?: boolean;
}

const presentations = new Map<string, ConversationPresentation>();
const listeners = new Set<() => void>();
let revision = 0;
let batchDepth = 0;
let batchDirty = false;

function notify(): void {
	if (batchDepth > 0) {
		batchDirty = true;
		return;
	}
	revision += 1;
	for (const listener of listeners) listener();
}

/** Coalesce multiple presentation updates in one synchronous turn into a single
 * revision increment and listener fan-out. */
export function batchConversationPresentation(fn: () => void): void {
	batchDepth += 1;
	try {
		fn();
	} finally {
		batchDepth -= 1;
		if (batchDepth === 0 && batchDirty) {
			batchDirty = false;
			notify();
		}
	}
}

export function publishConversationTitle(
	agentId: string,
	title: string | null,
): void {
	const normalized = sanitizeSessionTitle(title);
	if (!normalized || presentations.get(agentId)?.title === normalized) return;
	presentations.set(agentId, {
		...presentations.get(agentId),
		title: normalized,
	});
	notify();
}

export function conversationTitle(
	agentId: string | undefined,
): string | undefined {
	return agentId ? presentations.get(agentId)?.title : undefined;
}

export function publishConversationPlace(
	agentId: string,
	place: "cloud" | undefined,
	missingCloudThread = false,
): void {
	const previous = presentations.get(agentId);
	if (
		previous?.place === place &&
		!!previous?.missingCloudThread === missingCloudThread
	)
		return;
	presentations.set(agentId, { ...previous, place, missingCloudThread });
	notify();
}

/** A cloud Chat starts again only on its own thread, with a provider whose
 * cloud can continue one. */
function resumableCloudThread(provider: string, hasThread: boolean): boolean {
	return hasThread && canResumeCloud(provider);
}

/** `page` is a cloud Chat that nothing can start again. */
export function cloudChatIsFinal(
	page:
		| {
				readonly place?: { readonly kind: string };
				readonly binding: {
					readonly providerId: string;
					readonly providerConversationRef: string | null;
				};
		  }
		| null
		| undefined,
): boolean {
	return (
		page?.place?.kind === "cloud" &&
		!resumableCloudThread(page.binding.providerId, !!page.binding.providerConversationRef)
	);
}

/** Only an observed cloud conversation can rule out a Chat restart here. */
export function cannotResumeCloudChat(agent: { id: string; provider: string }): boolean {
	const observed = presentations.get(agent.id);
	return (
		observed?.place === "cloud" &&
		!resumableCloudThread(agent.provider, !observed.missingCloudThread)
	);
}

export function conversationPlace(
	agentId: string | undefined,
): "cloud" | undefined {
	return agentId ? presentations.get(agentId)?.place : undefined;
}

/** Complete native snapshots replace file-derived presentation. Exact identity
 * prevents a switched pane from borrowing the previous conversation's activity. */
export function publishConversationMetadata(
	agentId: string,
	conversationId: string,
	metadata: {
		title: string | null;
		activityAt: string | null;
		prompt?: string;
	},
): void {
	const previous = presentations.get(agentId);
	const parsedAt =
		metadata.activityAt === null ? NaN : Date.parse(metadata.activityAt);
	const next = {
		conversationId,
		title:
			sanitizeSessionTitle(metadata.title) ||
			(previous?.conversationId === conversationId
				? previous.title
				: undefined),
		activityAt:
			Number.isFinite(parsedAt) && parsedAt >= 0 ? parsedAt : undefined,
		prompt: metadata.prompt,
		...(previous?.place ? { place: previous.place, missingCloudThread: previous.missingCloudThread } : {}),
	};
	if (
		previous?.conversationId === next.conversationId &&
		previous?.title === next.title &&
		previous?.activityAt === next.activityAt &&
		previous?.prompt === next.prompt
	)
		return;
	presentations.set(agentId, next);
	notify();
}

export function conversationPrompt(
	agentId: string,
	conversationId: string | undefined,
): string | undefined {
	const value = presentations.get(agentId);
	return conversationId && value?.conversationId === conversationId
		? value.prompt
		: undefined;
}

export function conversationActivityAt(
	agentId: string,
	conversationId: string | undefined,
): number | undefined {
	const value = presentations.get(agentId);
	return conversationId && value?.conversationId === conversationId
		? value.activityAt
		: undefined;
}

/** Monotonic change counter — the useSyncExternalStore snapshot. */
export function conversationPresentationRevision(): number {
	return revision;
}

export function subscribeConversationPresentation(listener: () => void): () => void {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}
