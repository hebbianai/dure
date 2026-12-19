/** Reads the hooks a provider skips because nobody has approved them, which
 * the backend keeps in the timeline as evidence where that changed
 * (dure-app `AgentSkippedHooksV1`). */

import type {
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationTypes";

/** dure_app::AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1 */
const HOOKS_SKIPPED_EVIDENCE_KIND = "hooks_skipped";

const SOURCES = ["project", "user", "plugin", "other"] as const;
const REASONS = ["new", "changed"] as const;

export interface SkippedHook {
	/** The event it runs on, as the provider's settings name it (`Stop`). */
	readonly event: string;
	readonly source: (typeof SOURCES)[number];
	readonly reason: (typeof REASONS)[number];
}

export interface SkippedHooks {
	readonly count: number;
	/** The first of them; `count` has them all. */
	readonly hooks: readonly SkippedHook[];
}

function readHook(value: unknown): SkippedHook[] {
	const hook = (value ?? {}) as Record<string, unknown>;
	const reason = REASONS.find((known) => known === hook.reason);
	if (typeof hook.event !== "string" || !hook.event || !reason) return [];
	const source = SOURCES.find((known) => known === hook.source) ?? "other";
	return [{ event: hook.event, source, reason }];
}

/** The skipped hooks `body` holds; undefined for any other body, and for
 * evidence of this kind that doesn't read, which no reader shows. */
export function readSkippedHooks(
	body: AgentTimelineItemBodyV1,
): SkippedHooks | undefined {
	if (
		body.type !== "provider_evidence" ||
		body.kind !== HOOKS_SKIPPED_EVIDENCE_KIND
	)
		return undefined;
	const value = body.value as { count?: unknown; hooks?: unknown } | null;
	if (!Number.isSafeInteger(value?.count) || !Array.isArray(value?.hooks))
		return undefined;
	return { count: value.count as number, hooks: value.hooks.flatMap(readHook) };
}

/** The row that says which hooks don't run now: the newest of its kind, and
 * none once that one names no hook. An older one is no longer true. */
export function currentSkippedHooksRow(
	rows: readonly AgentTimelineRowV1[],
): AgentTimelineRowV1 | undefined {
	for (let index = rows.length - 1; index >= 0; index -= 1) {
		const row = rows[index];
		const skipped = row && readSkippedHooks(row.item.body);
		if (skipped) return skipped.count > 0 ? row : undefined;
	}
	return undefined;
}
