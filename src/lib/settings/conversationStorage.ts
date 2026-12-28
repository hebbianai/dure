// Pure presentation rules for Settings → Storage: Agent conversations (#4898).
//
// Freshness threshold: a missing snapshot or one older than 24 hours triggers
// one bounded background walk when Storage opens; a fresher snapshot is shown
// as-is with its age and Refresh button.

import type {
	ConversationOtherBytes,
	ConversationProjectBytes,
	ConversationProviderBytes,
	ConversationStorageReport,
	ConversationStorageSnapshot,
} from "@/lib/ipc/dureStorage";
import { formatSize } from "@/lib/usage/systemResources";
import { PROVIDERS, type Provider } from "@/types";

export const STALE_CONVERSATION_SNAPSHOT_MS = 24 * 60 * 60 * 1000;

export function shouldMeasureConversationsOnOpen(
	report: ConversationStorageReport,
	nowMs: number = Date.now(),
): boolean {
	if (!report.snapshot) return true;
	return nowMs - report.snapshot.measuredAtMs > STALE_CONVERSATION_SNAPSHOT_MS;
}

const KNOWN_PROVIDERS: ReadonlySet<string> = new Set(Object.keys(PROVIDERS));

export function conversationProviderLabel(provider: string): string {
	if (KNOWN_PROVIDERS.has(provider)) {
		return PROVIDERS[provider as Provider].label;
	}
	return provider;
}

/** Formats elapsed walk time in whole seconds (minimum 1 second). */
export function stoppedElapsedSeconds(elapsedMs: number): number {
	return Math.max(1, Math.round(elapsedMs / 1000));
}

export type GeminiRetentionAge =
	| { readonly unit: "day"; readonly count: number }
	| { readonly unit: "hour"; readonly count: number };

/** Parses Gemini CLI's `sessionRetention.maxAge` (e.g. `"30d"`, `"2w"`, `"12h"`)
 * into whole days or hours. Returns `null` when absent or unreadable so the UI
 * omits the sentence rather than displaying raw config text. */
export function parseGeminiRetentionAge(
	raw: string | null | undefined,
): GeminiRetentionAge | null {
	if (!raw) return null;
	const match = /^(\d+)\s*([dhw])$/i.exec(raw.trim());
	if (!match) return null;
	const count = Number(match[1]);
	if (!Number.isSafeInteger(count) || count <= 0) return null;
	const unit = match[2].toLowerCase();
	if (unit === "d") return { unit: "day", count };
	if (unit === "w") return { unit: "day", count: count * 7 };
	return { unit: "hour", count };
}

export interface ConversationRowModel {
	readonly key: string;
	/** Registered project ID, or `null` for `Other folders` (never offered for removal). */
	readonly projectId: string | null;
	readonly name: string;
	readonly subtitle: string | null;
	readonly size: string;
	readonly oldSize: string | null;
	readonly oldConversationCount: number;
	/** Canonical provider IDs that hold old conversations for this project. */
	readonly oldProviderIds: readonly string[];
	/** Display names of providers that hold old conversations for this project. */
	readonly oldProviderLabels: readonly string[];
	/** Present only when more than one provider contributes to this row. */
	readonly providersBreakdown: string | null;
}

function providerBreakdown(
	providers: readonly ConversationProviderBytes[],
): string | null {
	if (providers.length <= 1) return null;
	return providers
		.map(
			(entry) =>
				`${conversationProviderLabel(entry.provider)} ${formatSize(entry.totalBytes)}`,
		)
		.join(", ");
}

function oldProviderIds(
	providers: readonly ConversationProviderBytes[],
): string[] {
	return providers
		.filter((entry) => entry.oldConversationCount > 0)
		.map((entry) => entry.provider);
}

function projectRow(project: ConversationProjectBytes): ConversationRowModel {
	const oldProviders = oldProviderIds(project.providers);
	return {
		key: `project:${project.projectId}`,
		projectId: project.projectId,
		name: project.displayName,
		subtitle: null,
		size: formatSize(project.totalBytes),
		oldSize: project.oldBytes > 0 ? formatSize(project.oldBytes) : null,
		oldConversationCount: project.oldConversationCount,
		oldProviderIds: oldProviders,
		oldProviderLabels: oldProviders.map(conversationProviderLabel),
		providersBreakdown: providerBreakdown(project.providers),
	};
}

function otherRow(
	other: ConversationOtherBytes,
	labels: { name: string; subtitle: string },
): ConversationRowModel {
	return {
		key: "other",
		projectId: null,
		name: labels.name,
		subtitle: labels.subtitle,
		size: formatSize(other.totalBytes),
		oldSize: other.oldBytes > 0 ? formatSize(other.oldBytes) : null,
		oldConversationCount: other.oldConversationCount,
		oldProviderIds: [],
		oldProviderLabels: [],
		providersBreakdown: providerBreakdown(other.providers),
	};
}

/** One row per project (largest first as returned by the backend), with
 * `Other folders` last when present. */
export function conversationRows(
	snapshot: ConversationStorageSnapshot,
	otherLabels: { name: string; subtitle: string },
): ConversationRowModel[] {
	const rows = snapshot.projects.map(projectRow);
	if (snapshot.other) {
		rows.push(otherRow(snapshot.other, otherLabels));
	}
	return rows;
}
