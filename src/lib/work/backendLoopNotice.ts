import { create } from "zustand";
import { t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	createErrorIncident,
	type ErrorDiagnosticReference,
	type ErrorIncident,
} from "@/lib/platform/errorIncident";

/** All 23 persistent backend background loops (`BackgroundLoop` in
 * `crates/dure-app/provider-runtime/src/backend_log/event.rs`), mapped to
 * plain-language Work copy so the notice never exposes internal loop names. */
export const BACKEND_LOOP_MESSAGE_KEYS: Readonly<Record<string, string>> =
	Object.freeze({
		dispatch_deadlines: "work.backendLoop.loop.dispatchDeadlines",
		interaction_wake: "work.backendLoop.loop.interactionWake",
		unread_alerts: "work.backendLoop.loop.unreadAlerts",
		agent_runtime_at_rest: "work.backendLoop.loop.agentRuntimeAtRest",
		agent_compaction: "work.backendLoop.loop.agentCompaction",
		child_result_delivery: "work.backendLoop.loop.childResultDelivery",
		commitments: "work.backendLoop.loop.commitments",
		storage_warning: "work.backendLoop.loop.storageWarning",
		first_prompt: "work.backendLoop.loop.firstPrompt",
		pull_requests: "work.backendLoop.loop.pullRequests",
		pull_request_follow: "work.backendLoop.loop.pullRequestFollow",
		pull_request_review: "work.backendLoop.loop.pullRequestReview",
		agent_lifecycle: "work.backendLoop.loop.agentLifecycle",
		schedules: "work.backendLoop.loop.schedules",
		agent_start_queue: "work.backendLoop.loop.agentStartQueue",
		schedule_lifecycle: "work.backendLoop.loop.scheduleLifecycle",
		workflow_graph: "work.backendLoop.loop.workflowGraph",
		agent_runtime_recovery: "work.backendLoop.loop.agentRuntimeRecovery",
		managed_rehost_recovery: "work.backendLoop.loop.managedRehostRecovery",
		idle: "work.backendLoop.loop.idle",
		client_links: "work.backendLoop.loop.clientLinks",
		worktree_trust: "work.backendLoop.loop.worktreeTrust",
		chat_continuation: "work.backendLoop.loop.chatContinuation",
	});

export interface BackendLoopIssue {
	/** Stable identity for one failure episode on one backend profile. */
	readonly key: string;
	readonly profileId: string;
	readonly local: boolean;
	readonly version: string | null;
	readonly loop: string;
	readonly place: string | null;
	readonly sinceMs: number | null;
}

export interface DismissedBackendLoop {
	readonly key: string;
	readonly profileId: string;
}

export interface VisibleBackendLoopNotice {
	readonly primary: BackendLoopIssue;
	readonly extraCount: number;
	readonly issues: readonly BackendLoopIssue[];
}

interface BackendLoopDismissalState {
	readonly dismissed: readonly DismissedBackendLoop[];
	dismiss(issues: readonly BackendLoopIssue[]): void;
	prune(
		localBackend: BackendStatus | null,
		backends: readonly BackendStatus[],
		issues: readonly BackendLoopIssue[],
	): void;
	reset(): void;
}

/** Keeps dismissed failing-loop episodes across Work ↔ Spaces/Channels view
 * switches, pruning an entry only once its backend actually reports recovery
 * (never when a server is transiently unreachable or still checking). */
export const useBackendLoopDismissalStore = create<BackendLoopDismissalState>(
	(set) => ({
		dismissed: [],
		dismiss: (issues) =>
			set((state) => {
				const seen = new Set(state.dismissed.map((entry) => entry.key));
				const added = issues
					.filter((issue) => !seen.has(issue.key))
					.map((issue) => ({ key: issue.key, profileId: issue.profileId }));
				return added.length > 0
					? { dismissed: [...state.dismissed, ...added] }
					: state;
			}),
		prune: (localBackend, backends, issues) =>
			set((state) => {
				const next = pruneDismissedLoopEntries(
					state.dismissed,
					localBackend,
					backends,
					issues,
				);
				return next === state.dismissed ? state : { dismissed: next };
			}),
		reset: () => set({ dismissed: [] }),
	}),
);

function versionOf(status: BackendStatus): string | null {
	return "version" in status ? status.version : null;
}

function issuesFromStatus(
	status: BackendStatus,
	local: boolean,
): BackendLoopIssue[] {
	if (!status.failingLoops?.length) return [];
	const version = versionOf(status);
	return status.failingLoops.map((entry) => ({
		key: `${status.profileId}\0${entry.loop}\0${entry.sinceMs ?? 0}`,
		profileId: status.profileId,
		local,
		version,
		loop: entry.loop,
		place: entry.place,
		sinceMs: entry.sinceMs,
	}));
}

/** Collects active failing background loops across this computer's backend
 * (first) and any remote SSH backends (ordered by profile ID). */
export function collectFailingBackendLoops(
	localBackend: BackendStatus | null,
	backends: readonly BackendStatus[],
): readonly BackendLoopIssue[] {
	const localIssues = localBackend ? issuesFromStatus(localBackend, true) : [];
	const remoteIssues = [...backends]
		.sort((left, right) =>
			left.profileId < right.profileId
				? -1
				: left.profileId > right.profileId
					? 1
					: 0,
		)
		.flatMap((backend) => issuesFromStatus(backend, false));
	return [...localIssues, ...remoteIssues];
}

/** Drops dismissed episodes that are no longer reported on backends that
 * actually answered, keeping dismissals intact while a backend is transiently
 * unreachable or checking so reconnects do not re-pop a dismissed banner. */
export function pruneDismissedLoopEntries(
	dismissed: readonly DismissedBackendLoop[],
	localBackend: BackendStatus | null,
	backends: readonly BackendStatus[],
	issues: readonly BackendLoopIssue[],
): readonly DismissedBackendLoop[] {
	if (dismissed.length === 0) return dismissed;
	const activeKeys = new Set(issues.map((issue) => issue.key));
	const uncertainProfiles = new Set<string>();
	for (const status of [localBackend, ...backends]) {
		if (
			status &&
			(status.kind === "unreachable" || status.kind === "checking")
		) {
			uncertainProfiles.add(status.profileId);
		}
	}
	const kept = dismissed.filter(
		(entry) =>
			activeKeys.has(entry.key) || uncertainProfiles.has(entry.profileId),
	);
	return kept.length === dismissed.length ? dismissed : kept;
}

/** The single notice Work displays, or null when every active failing loop is
 * either recovered or dismissed. */
export function visibleBackendLoopNotice(
	issues: readonly BackendLoopIssue[],
	dismissed: readonly DismissedBackendLoop[],
): VisibleBackendLoopNotice | null {
	const dismissedKeys = new Set(dismissed.map((entry) => entry.key));
	const remaining = issues.filter((issue) => !dismissedKeys.has(issue.key));
	if (remaining.length === 0) return null;
	return {
		primary: remaining[0],
		extraCount: remaining.length - 1,
		issues: remaining,
	};
}

const BACKEND_LOOP_MESSAGE_MAP: ReadonlyMap<string, string> = new Map(
	Object.entries(BACKEND_LOOP_MESSAGE_KEYS),
);

/** Plain-language sentence for the notice banner; never includes raw loop IDs. */
export function backendLoopNoticeMessage(
	notice: VisibleBackendLoopNotice,
	serverDisplayName?: string,
): string {
	const key =
		BACKEND_LOOP_MESSAGE_MAP.get(notice.primary.loop) ??
		"work.backendLoop.loop.unknown";
	const base = t(key);
	const scoped = notice.primary.local
		? base
		: t("work.backendLoop.onServer", {
				server: serverDisplayName || notice.primary.profileId,
				message: base,
			});
	if (notice.extraCount === 0) return scoped;
	return notice.extraCount === 1
		? t("work.backendLoop.moreOne", { message: scoped })
		: t("work.backendLoop.moreOther", {
				message: scoped,
				count: notice.extraCount,
			});
}

function safeOccurredAtIso(
	sinceMs: number | null | undefined,
	fallbackIso: string,
): string {
	if (typeof sinceMs !== "number" || !Number.isFinite(sinceMs)) {
		return fallbackIso;
	}
	const date = new Date(sinceMs);
	return Number.isNaN(date.getTime()) ? fallbackIso : date.toISOString();
}

/** Builds the redacted error report incident for ErrorReportDialog (#5641):
 * includes only the loop name(s), sanitized crate-relative code location(s),
 * and Dure's version — never server names, hostnames, paths, or user data. */
export function buildBackendLoopErrorIncident(
	issues: readonly BackendLoopIssue[],
	appVersion: string | null | undefined,
	nowIso = new Date().toISOString(),
): ErrorIncident {
	const primary = issues[0];
	const occurredAt = safeOccurredAtIso(primary?.sinceMs, nowIso);
	const seenLoops = new Set<string>();
	const loopDiagnostics: ErrorDiagnosticReference[] = [];
	const versions = new Set<string>();
	const summaryParts: string[] = [];

	for (const issue of issues) {
		const loopKey = `${issue.loop}\0${issue.place ?? ""}`;
		if (!seenLoops.has(loopKey)) {
			seenLoops.add(loopKey);
			loopDiagnostics.push({
				kind: "backend_loop",
				code: issue.loop,
				...(issue.place ? { reference: issue.place } : {}),
			});
			summaryParts.push(
				issue.place ? `${issue.loop} at ${issue.place}` : issue.loop,
			);
		}
		if (issue.version) versions.add(issue.version);
	}
	if (versions.size === 0 && appVersion) versions.add(appVersion);

	const versionList = [...versions];
	const versionDiagnostics: ErrorDiagnosticReference[] = versionList.map(
		(version) => ({
			kind: "backend_version",
			code: version,
		}),
	);
	const versionSuffix =
		versionList.length > 0 ? ` (Dure ${versionList.join(", ")})` : "";
	const description =
		summaryParts.length === 0
			? `Background loop keeps panicking${versionSuffix}`
			: summaryParts.length === 1
				? `Background loop ${summaryParts[0]} keeps panicking${versionSuffix}`
				: `Background loops keep panicking: ${summaryParts.join(", ")}${versionSuffix}`;

	return createErrorIncident({
		boundary: "backend-loop",
		surface: "main",
		occurredAt,
		error: Object.assign(new Error(description), {
			name: "BackendLoopPanic",
			stack: undefined,
		}),
		diagnostics: [...loopDiagnostics, ...versionDiagnostics],
	});
}
