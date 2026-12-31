import { PROVIDER_CHECKING } from "../../../cli/lib/contracts/launch-provider.mjs";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import type { LaunchPermissionSelection } from "@/lib/agents/providerPermissions";
import { currentLang, t } from "@/lib/i18n";
import {
	WORKING_AGENTS_MAX_LIMIT,
	WORKING_AGENTS_MIN_LIMIT,
	type EnqueueAgentStartInput,
	type QueuedStartRestore,
	type QueuedStartSummary,
	type QueuedStartWaitReason,
} from "@/lib/ipc/dureAgentStartQueue";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { serverName } from "@/lib/team/direct/directServers";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { PROVIDERS, type Provider, type SshHostConfig } from "@/types";

export { WORKING_AGENTS_MAX_LIMIT, WORKING_AGENTS_MIN_LIMIT };

export interface QueuedWorkEntry {
	readonly key: string;
	readonly profileId: string;
	readonly item: QueuedStartSummary;
}

export type QueueRecoveryKind = "account" | "model" | "permission";

export type QueuedStartFieldPatch =
	| { readonly kind: "undo" }
	| {
			readonly kind: "account";
			readonly executionProfile: AgentExecutionProfileV1;
	  }
	| { readonly kind: "model"; readonly model: string | null }
	| {
			readonly kind: "permission";
			readonly permission: LaunchPermissionSelection;
	  };

export function normalizeWorkingAgentsLimit(value: number): number {
	const truncated = Number.isFinite(value)
		? Math.trunc(value)
		: WORKING_AGENTS_MIN_LIMIT;
	return Math.min(
		WORKING_AGENTS_MAX_LIMIT,
		Math.max(WORKING_AGENTS_MIN_LIMIT, truncated),
	);
}

const KEY_SEPARATOR = "\u0000";

export function queueItemKey(profileId: string, queueId: string): string {
	return `${profileId}${KEY_SEPARATOR}${queueId}`;
}

export function parseQueueItemKey(
	key: string,
): { readonly profileId: string; readonly queueId: string } | null {
	const index = key.indexOf(KEY_SEPARATOR);
	if (index <= 0 || index === key.length - 1) return null;
	return {
		profileId: key.slice(0, index),
		queueId: key.slice(index + 1),
	};
}

interface QueueWaitReasonContext {
	readonly serverName?: string | null;
	readonly providerId?: string | null;
}

/** Resolves the display name of the remote server a queued start belongs to, or
 * `null` when the start is waiting on this computer. */
export function queuedEntryServerName(
	profileId: string,
	routeAuthority: DureBackendRouteAuthorityV1 | undefined,
	sshHosts: readonly SshHostConfig[],
): string | null {
	if (profileId === LOCAL_BACKEND_PROFILE) return null;
	if (routeAuthority?.target.source === "ssh") {
		return serverName(routeAuthority.target, sshHosts);
	}
	return sshHosts.find((host) => host.id === profileId)?.name ?? profileId;
}

interface QueuedWorkPlaceGroup {
	readonly profileId: string;
	readonly heading: string | null;
	readonly entries: readonly QueuedWorkEntry[];
}

/** Groups waiting starts by place so each machine's `#1, #2, …` line stays clear.
 * When only one place has waiting starts, returns a single group with no heading.
 * When more than one place has waiting starts, this computer comes first with no
 * heading, followed by each remote server under its display name. */
export function groupQueuedWorkEntries(
	entries: readonly QueuedWorkEntry[],
	serverNameOf?: (entry: QueuedWorkEntry) => string | null,
): readonly QueuedWorkPlaceGroup[] {
	if (entries.length === 0) return [];
	const byProfile = new Map<string, QueuedWorkEntry[]>();
	for (const entry of entries) {
		const bucket = byProfile.get(entry.profileId);
		if (bucket) {
			bucket.push(entry);
		} else {
			byProfile.set(entry.profileId, [entry]);
		}
	}
	const profiles = [...byProfile.keys()].sort((a, b) => {
		if (a === LOCAL_BACKEND_PROFILE) return -1;
		if (b === LOCAL_BACKEND_PROFILE) return 1;
		return 0;
	});
	const multiplePlaces = profiles.length > 1;
	return profiles.map((profileId) => {
		const groupEntries = byProfile.get(profileId) ?? [];
		const heading =
			multiplePlaces && profileId !== LOCAL_BACKEND_PROFILE
				? (serverNameOf?.(groupEntries[0]) ?? profileId)
				: null;
		return {
			profileId,
			heading,
			entries: groupEntries,
		};
	});
}

/** Whether Start now is enabled for a queued item:
 * - Enabled when waiting only for room on this computer (or no wait reason).
 * - Enabled when folder trust needs the person's answer (Start now opens Dure's
 *   trust question) or when a non-unreadable launch/setup block can be retried.
 * - Disabled when the login has no room (`usage_limit`) or when a removed
 *   account, model, or permission must be replaced first. */
export function canStartQueuedItemNow(
	item: Pick<QueuedStartSummary, "canStartNow" | "waitReason" | "unreadable">,
): boolean {
	if (item.unreadable) return false;
	const reason = item.waitReason;
	if (!reason) return item.canStartNow;
	switch (reason.kind) {
		case "computer_busy":
			return item.canStartNow;
		case "usage_limit":
		case "account_removed":
		case "permission_removed":
		case "model_unavailable":
		case "unknown":
			return false;
		case "folder_unavailable":
			return item.canStartNow && reason.fromLaunch;
		case "start_blocked":
			return (
				item.canStartNow &&
				(reason.fromLaunch ||
					reason.code === "not_installed" ||
					reason.code === PROVIDER_CHECKING ||
					reason.code === "agent_spawn_no_provider_room")
			);
		case "sign_in_required":
			return item.canStartNow && reason.fromLaunch;
	}
}

export function queueRecoveryKind(
	reason: QueuedStartWaitReason | null,
): QueueRecoveryKind | null {
	if (!reason) return null;
	switch (reason.kind) {
		case "account_removed":
			return "account";
		case "model_unavailable":
			return "model";
		case "permission_removed":
			return "permission";
		default:
			return null;
	}
}

export function queueProviderLabel(providerId: string | null): string | null {
	if (!providerId) return null;
	if (providerId === "auto") return t("settings.general.defaultProvider.auto");
	if (providerId in PROVIDERS) {
		return PROVIDERS[providerId as Provider].label;
	}
	return providerId;
}

function loginTargetLabel(
	providerId: string | null,
	accountName: string | null,
): string | null {
	const provider = queueProviderLabel(providerId);
	if (provider && accountName) return `${provider} (${accountName})`;
	return accountName ?? provider;
}

/** Formats "Added ..." timestamp: time alone today, else date and time. */
export function formatQueueAddedTime(
	createdAtMs: number,
	nowMs: number,
	language: string = currentLang(),
): string {
	return dayAndClockIn(language, createdAtMs, nowMs);
}

/** Formats why a queued start is waiting, with reset times using `dayAndClockIn`.
 * Every reason is a complete sentence (fact then step). When `context.serverName`
 * is non-null, computer-scoped lines name that server instead of "this computer". */
export function formatQueueWaitReason(
	reason: QueuedStartWaitReason | null,
	nowMs: number,
	language: string = currentLang(),
	context?: QueueWaitReasonContext,
): string {
	const server = context?.serverName?.trim() || null;
	const provider =
		queueProviderLabel(context?.providerId ?? null) ?? t("common.provider");
	if (!reason) return t("work.queue.reason.waiting");
	switch (reason.kind) {
		case "computer_busy":
			if (reason.memoryCritical) {
				return server
					? t("work.queue.reason.memoryBusyOnServer", { server })
					: t("work.queue.reason.memoryBusy");
			}
			if (reason.loadCritical) {
				return server
					? t("work.queue.reason.loadBusyOnServer", { server })
					: t("work.queue.reason.loadBusy");
			}
			return server
				? t("work.queue.reason.computerBusyOnServer", {
						server,
						working: reason.workingAgents,
						limit: reason.maxWorking,
					})
				: t("work.queue.reason.computerBusy", {
						working: reason.workingAgents,
						limit: reason.maxWorking,
					});
		case "usage_limit": {
			const target = loginTargetLabel(reason.providerId, reason.accountName);
			if (reason.resetsAtMs !== null) {
				const until = dayAndClockIn(language, reason.resetsAtMs, nowMs);
				return target
					? t("work.queue.reason.usageLimitNamedUntil", { target, until })
					: t("work.queue.reason.usageLimitUntil", { until });
			}
			return target
				? t("work.queue.reason.usageLimitNamed", { target })
				: t("work.queue.reason.usageLimit");
		}
		case "sign_in_required": {
			const target = loginTargetLabel(reason.providerId, reason.accountName);
			return target
				? t("work.queue.reason.signInNamed", { target })
				: t("work.queue.reason.signIn");
		}
		case "account_removed":
			return reason.accountName
				? t("work.queue.reason.accountRemovedNamed", {
						account: reason.accountName,
					})
				: t("work.queue.reason.accountRemoved");
		case "permission_removed":
			return t("work.queue.reason.permissionRemoved");
		case "model_unavailable":
			if (reason.providerId === "auto" && !reason.model) return t("work.queue.reason.kindNoModel");
			return reason.model
				? t("work.queue.reason.modelUnavailableNamed", {
						model: reason.model,
					})
				: t("work.queue.reason.modelUnavailable");
		case "folder_unavailable":
			if (reason.trustRequired) {
				return t("work.queue.reason.folderTrust", { provider });
			}
			return server
				? t("work.queue.reason.folderMissingOnServer", { server })
				: t("work.queue.reason.folderMissing");
		case "start_blocked":
			if (reason.code === PROVIDER_CHECKING) return t("work.queue.reason.checkingAccounts");
			if (reason.code === "agent_start_queue_unreadable_row") {
				return t("work.queue.reason.unreadable");
			}
			if (reason.code === "not_installed") {
				return server
					? t("work.queue.reason.notInstalledOnServer", { provider, server })
					: t("work.queue.reason.notInstalled", { provider });
			}
			return t("work.queue.reason.startBlocked");
		case "unknown":
			return t("work.queue.reason.waiting");
	}
}

/** Builds a re-enqueue request from a saved `restore` payload, changing only the
 * patched field (or nothing for Undo) while preserving prompt, attachments,
 * folder/worktree, name, parent, and queue options. */
export function patchQueuedStartRestore(
	restore: QueuedStartRestore,
	patch: QueuedStartFieldPatch,
	freshIdempotencyKey: string,
): EnqueueAgentStartInput {
	const nextStart: Record<string, unknown> = {
		...restore.start,
		idempotencyKey: freshIdempotencyKey,
	};
	switch (patch.kind) {
		case "undo":
			break;
		case "account":
			nextStart.executionProfile = patch.executionProfile;
			if (
				patch.executionProfile.kind === "credential_reference" &&
				patch.executionProfile.credential_generation
			) {
				nextStart.accountChoice = "fixed";
			} else {
				delete nextStart.accountChoice;
			}
			break;
		case "model":
			if (patch.model) {
				delete nextStart.workLevel;
				nextStart.model = patch.model;
			} else {
				delete nextStart.model;
			}
			delete nextStart.effort;
			break;
		case "permission":
			if (patch.permission === "inherit") {
				delete nextStart.permissionOverride;
			} else {
				nextStart.permissionOverride = patch.permission;
			}
			break;
	}
	return {
		idempotencyKey: freshIdempotencyKey,
		start: nextStart,
		...(restore.issue ? { issue: restore.issue } : {}),
		...(patch.kind !== "permission" && restore.permissionInherited
			? { permissionInherited: true }
			: {}),
		source: restore.source,
		notify: restore.notify,
		noRecovery: restore.noRecovery,
		ephemeral: restore.ephemeral,
	};
}

export function queueMatchesSearch(
	entry: QueuedWorkEntry,
	rawQuery: string,
	serverName?: string | null,
): boolean {
	const query = rawQuery.trim().toLowerCase();
	if (!query) return true;
	const { item } = entry;
	const provider = queueProviderLabel(item.providerId);
	return [
		item.title,
		item.projectName,
		item.accountName,
		item.providerId,
		provider,
		item.notePreview,
		serverName,
	].some((value) => typeof value === "string" && value.toLowerCase().includes(query));
}
