import type { Provider } from "@/types";
import { type DeferredText, DeferredTextError } from "@/lib/i18n";
import { createBroadcast } from "@/lib/state/broadcast";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";

interface UpdateNoticeAction {
	label: DeferredText;
	progressLabel: DeferredText;
	disabled?: boolean;
	completion: "resolve" | "retain";
	run: () => void | Promise<void>;
}

interface AppRelease {
	version: string;
	installed: boolean;
	/** Nothing is left to download: the press restarts Dure, as the card says. */
	restarts: boolean;
	/** What it changes since the running version, when its feed says so. */
	whatsNew?: { since: string; entries: readonly WhatsNewEntry[] };
}

export function appReleaseMessageKey(release: AppRelease) {
	return release.installed ? "platform.updater.installed" : "platform.updater.reminder";
}

/** A notice stays up across a language switch, so its copy is DeferredText
 * that the card resolves each time it draws. */
export interface UpdateNotice {
	sourceRef: string;
	revision: string;
	title: DeferredText;
	description: DeferredText;
	impact: DeferredText;
	details?: DeferredText;
	/** Application releases surface ahead of optional tool maintenance. */
	importance?: "application" | "maintenance";
	/** The rail and reminder need the release without parsing card copy or revision. */
	appRelease?: AppRelease;
	providerUpdates?: readonly Provider[];
	progress?: { label: DeferredText; percent?: number };
	primaryAction: UpdateNoticeAction;
	/** Stops the running action, while it still can be. */
	cancel?: () => void;
}

interface UpdateNoticeProjection extends UpdateNotice {
	phase: "ready" | "running" | "failed";
	error?: DeferredText;
}

export interface UpdateNoticeSnapshot {
	/** Whether the card is on screen. A new update never opens it: the person
	 * does, from the side rail's mark or by starting an update. */
	open: boolean;
	notices: readonly UpdateNoticeProjection[];
	unresolvedCount: number;
}

interface StoredNotice {
	notice: UpdateNotice;
	phase: UpdateNoticeProjection["phase"];
	error?: DeferredText;
}

type Listener = () => void;

const changed = createBroadcast<void>();
const records = new Map<string, StoredNotice>();
let open = false;
let snapshot: UpdateNoticeSnapshot = {
	open,
	notices: [],
	unresolvedCount: 0,
};

function project(): UpdateNoticeSnapshot {
	const notices = [...records.values()].sort((a, b) => {
		// What the person started comes first, its failure too.
		const rank = (record: StoredNotice) =>
			(record.phase === "running" ? 4 : record.phase === "failed" ? 2 : 0) +
			(record.notice.importance === "application" ? 1 : 0);
		return rank(b) - rank(a);
	}).map(
		(record): UpdateNoticeProjection => ({
			...record.notice,
			phase: record.phase,
			...(record.error ? { error: record.error } : {}),
		}),
	);
	return { open, notices, unresolvedCount: notices.length };
}

function publish(): void {
	// Once nothing is left the card is closed, so a later update waits too.
	if (records.size === 0) open = false;
	snapshot = project();
	changed.publish();
}

export function updateNoticeSnapshot(): UpdateNoticeSnapshot {
	return snapshot;
}

export function subscribeUpdateNotices(listener: Listener): () => void {
	return changed.subscribe(listener);
}

/** Project one source-owned update without transferring install authority. */
export function upsertUpdateNotice(notice: UpdateNotice): void {
	const current = records.get(notice.sourceRef);
	records.set(notice.sourceRef, {
		notice,
		phase:
			current?.notice.revision === notice.revision ? current.phase : "ready",
		...(current?.notice.revision === notice.revision && current.error
			? { error: current.error }
			: {}),
	});
	publish();
}

export function clearUpdateNotice(sourceRef: string, revision?: string): void {
	const current = records.get(sourceRef);
	if (
		!current ||
		(revision !== undefined && current.notice.revision !== revision)
	) {
		return;
	}
	records.delete(sourceRef);
	publish();
}

/** Puts the card away; its updates stay counted on the mark. */
export function closeUpdateCard(): void {
	if (!open) return;
	open = false;
	publish();
}

/** Shows the card with every update that waits, if there is one. */
export function openUpdateCard(): void {
	if (open || records.size === 0) return;
	open = true;
	publish();
}

/** Invoke the exact revision action and ignore late completion for a replacement.
 * The person started it, so the card shows its progress, and its failure even
 * when they put the card away meanwhile. */
export async function performUpdateNoticeAction(
	sourceRef: string,
): Promise<void> {
	const selected = records.get(sourceRef);
	if (!selected || selected.phase === "running" || selected.notice.primaryAction.disabled) return;
	const revision = selected.notice.revision;
	records.set(sourceRef, { ...selected, phase: "running", error: undefined });
	open = true;
	publish();
	try {
		await selected.notice.primaryAction.run();
		const current = records.get(sourceRef);
		if (!current || current.notice.revision !== revision) return;
		if (selected.notice.primaryAction.completion === "resolve") {
			records.delete(sourceRef);
		} else {
			records.set(sourceRef, { ...current, phase: "ready", error: undefined });
		}
		publish();
	} catch (cause) {
		const current = records.get(sourceRef);
		if (!current || current.notice.revision !== revision) return;
		records.set(sourceRef, {
			...current,
			phase: "failed",
			error:
				cause instanceof DeferredTextError
					? cause.deferred
					: cause instanceof Error
						? cause.message
						: String(cause),
		});
		open = true;
		publish();
	}
}

export function resetUpdateNotices(): void {
	if (records.size === 0) return;
	records.clear();
	publish();
}
