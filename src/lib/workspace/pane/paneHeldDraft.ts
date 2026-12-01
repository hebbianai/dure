import { useSyncExternalStore } from "react";
import type { HeldDraft } from "@/lib/agents/heldPrompts";

/** What the person decides about the unsent text that holds their agent's
 * messages: send it with the person's own Enter, or clear it with one
 * Backspace per character the Host counted. */
export type HeldDraftResolution = "submit" | "clear";

/** How a decision ended. `changed`: the text, or a dialog, changed since it
 * was shown, and nothing was written. `unavailable`: the pane could not send
 * it (detached, read-only, or the Host refused for another reason). */
export type HeldDraftOutcome = "written" | "changed" | "unavailable";

export type HeldDraftResolver = (
	revision: bigint,
	resolution: HeldDraftResolution,
) => Promise<HeldDraftOutcome>;

export interface PaneHeldDraft {
	readonly draft?: HeldDraft;
	/** Present only while the pane's terminal can write the decision. */
	readonly resolve?: HeldDraftResolver;
}

const EMPTY: PaneHeldDraft = {};
const panes = new Map<string, PaneHeldDraft>();
const listeners = new Set<() => void>();

function update(
	paneId: string,
	next: (current: PaneHeldDraft) => PaneHeldDraft,
) {
	const current = panes.get(paneId) ?? EMPTY;
	const updated = next(current);
	if (updated.draft === current.draft && updated.resolve === current.resolve)
		return;
	if (!updated.draft && !updated.resolve) panes.delete(paneId);
	else panes.set(paneId, updated);
	for (const listener of listeners) listener();
}

/** Window-local and in memory only, like the quick-command targets: the
 * person's text lives exactly as long as the pane's terminal attachment that
 * received it, and never reaches the store, storage or another window. */
export function publishPaneHeldDraft(
	paneId: string,
	draft: HeldDraft | undefined,
) {
	update(paneId, (current) =>
		sameDraft(current.draft, draft) ? current : { ...current, draft },
	);
}

/** The mounted terminal surface owns attachment, epoch and input authority;
 * unregistering also forgets the text it received. */
export function registerPaneHeldDraftResolver(
	paneId: string,
	resolve: HeldDraftResolver,
) {
	update(paneId, (current) => ({ ...current, resolve }));
	return () =>
		update(paneId, (current) =>
			current.resolve === resolve ? EMPTY : current,
		);
}

function sameDraft(a: HeldDraft | undefined, b: HeldDraft | undefined) {
	return (
		a === b ||
		(!!a && !!b && a.revision === b.revision && a.preview === b.preview)
	);
}

function subscribe(listener: () => void) {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

export function readPaneHeldDraft(paneId: string | undefined): PaneHeldDraft {
	return (paneId && panes.get(paneId)) || EMPTY;
}

export function usePaneHeldDraft(paneId: string | undefined): PaneHeldDraft {
	return useSyncExternalStore(subscribe, () => readPaneHeldDraft(paneId));
}

/** How long a row's request waits for the agent's pane to show its held
 * messages: long enough to reveal and attach a pane, short enough that a
 * request whose messages were released meanwhile never opens later. */
export const HELD_DRAFT_REVIEW_WINDOW_MS = 15_000;

const reviews = new Map<string, number>();

/** A row that says unsent text holds an agent's messages opens the agent's
 * pane with its held-messages popover open, where the text and the Send and
 * Clear actions are. */
export function requestHeldDraftReview(agentId: string, nowMs = Date.now()) {
	reviews.set(agentId, nowMs);
	for (const listener of listeners) listener();
}

/** Takes a pending request for this agent's popover, once. */
export function takeHeldDraftReview(
	agentId: string | undefined,
	nowMs = Date.now(),
): boolean {
	if (!agentId) return false;
	const requestedAt = reviews.get(agentId);
	if (requestedAt === undefined) return false;
	reviews.delete(agentId);
	for (const listener of listeners) listener();
	return nowMs - requestedAt <= HELD_DRAFT_REVIEW_WINDOW_MS;
}

export function useHeldDraftReviewRequested(agentId: string | undefined) {
	return useSyncExternalStore(subscribe, () =>
		agentId === undefined ? false : reviews.has(agentId),
	);
}
