/**
 * Pure model, wire parsers, formatting, grouping and search matching for the
 * phone's Waiting in line band (#4858). No DOM or Tauri calls.
 */

import {
	asNonEmptyString,
	asRecord,
	nonEmptyString,
	nonNegativeInteger,
	positiveInteger,
} from "@/lib/payloadGuards";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { PROVIDERS } from "../../cli/lib/contracts/provider-catalog.mjs";
import type { HubSessions } from "./allSessions";
import { currentLanguage, t } from "./i18n";
import type { WorkSearch } from "./workList";

export const QUEUE_CAPABILITY = "agent_spawn.queue.v1";
export const QUEUE_FOLD_KEY = "waiting-in-line";
const KEY_SEPARATOR = "\u0000";

export type PhoneQueuedStartWaitReason =
	| {
			readonly kind: "computer_busy";
			readonly workingAgents: number;
			readonly maxWorking: number;
			readonly loadCritical: boolean;
			readonly memoryCritical: boolean;
	  }
	| {
			readonly kind: "usage_limit";
			readonly providerId: string | null;
			readonly accountName: string | null;
			readonly resetsAtMs: number | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "sign_in_required";
			readonly providerId: string | null;
			readonly accountName: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "account_removed";
			readonly providerId: string;
			readonly accountName: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "permission_removed";
			readonly providerId: string;
	  }
	| {
			readonly kind: "model_unavailable";
			readonly providerId: string;
			readonly model: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "folder_unavailable";
			readonly trustRequired: boolean;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "start_blocked";
			readonly code: string;
			readonly fromLaunch: boolean;
	  }
	| { readonly kind: "unknown" };

export interface PhoneComputerRoom {
	readonly workingAgents: number;
	readonly maxWorking: number;
	readonly configuredMaxWorking: number | null;
	readonly autoMaxWorking: number;
	readonly loadLevel: string;
	readonly memoryLevel: string;
}

export interface PhoneQueuedStartSummary {
	readonly queueId: string;
	readonly idempotencyKey: string;
	readonly position: number;
	readonly title: string;
	readonly projectName: string | null;
	readonly providerId: string | null;
	readonly accountName: string | null;
	readonly model: string | null;
	readonly effort: string | null;
	readonly permissionMode: string | null;
	readonly notePreview: string;
	readonly createdAtMs: number;
	readonly updatedAtMs: number;
	readonly waitReason: PhoneQueuedStartWaitReason | null;
	readonly canStartNow: boolean;
	readonly unreadable: boolean;
}

export interface PhoneQueuedStartDetail extends PhoneQueuedStartSummary {
	readonly note: string;
}

export interface PhoneQueueListResult {
	readonly items: readonly PhoneQueuedStartSummary[];
	readonly room: PhoneComputerRoom | null;
}

export interface PhoneQueueDetailResult {
	readonly item: PhoneQueuedStartDetail;
	readonly room: PhoneComputerRoom | null;
}

export interface PhoneQueueStartNowResult {
	readonly queueId: string;
	readonly alreadyStarted: boolean;
	readonly agentId?: string;
	readonly operationId?: string;
	readonly folderQuestion?: string;
}

export interface PhoneQueueReorderResult {
	readonly queueId: string;
	readonly position: number;
	readonly items: readonly PhoneQueuedStartSummary[];
}

export interface PhoneQueueRemoveResult {
	readonly queueId: string;
	readonly removed: PhoneQueuedStartSummary;
	readonly undoToken?: string;
}

export type PhoneQueueUndoResult =
	| {
			readonly kind: "queued";
			readonly item: PhoneQueuedStartSummary;
			readonly room: PhoneComputerRoom | null;
	  }
	| {
			readonly kind: "already_started";
			readonly queueId: string;
			readonly agentId: string;
			readonly operationId: string;
	  };

export interface PhoneQueuedEntry {
	readonly key: string;
	readonly hubId: string;
	readonly computer: string;
	readonly isServer?: boolean;
	readonly reachable: boolean;
	readonly item: PhoneQueuedStartSummary;
}

/** A failed Undo or unconfirmed Take out kept on this phone so retries never
 * duplicate or lose the task. */
export interface PendingPhoneQueueUndo {
	readonly id: string;
	readonly kind?: "undo" | "remove";
	readonly hubId: string;
	readonly computer: string;
	readonly title: string;
	readonly undoToken: string;
	readonly queueId?: string;
	readonly error: string;
}

export interface PhoneQueuedPlaceGroup {
	readonly hubId: string;
	readonly heading: string | null;
	readonly entries: readonly PhoneQueuedEntry[];
}

export function phoneQueueKey(hubId: string, queueId: string): string {
	return `${hubId}${KEY_SEPARATOR}${queueId}`;
}

export function hubOffersQueue(
	hub: Pick<HubSessions, "agentSpawn"> | undefined,
): boolean {
	return hub?.agentSpawn?.capabilities.includes(QUEUE_CAPABILITY) === true;
}

function nullableString(value: unknown): string | null {
	return typeof value === "string" ? value : null;
}

function nullableInteger(value: unknown): number | null {
	return typeof value === "number" && Number.isSafeInteger(value) ? value : null;
}

export function parsePhoneQueueWaitReason(
	raw: unknown,
): PhoneQueuedStartWaitReason | null {
	if (raw === null || raw === undefined) return null;
	const value = asRecord(raw);
	if (typeof value?.kind !== "string") return { kind: "unknown" };
	switch (value.kind) {
		case "computer_busy":
			if (
				!nonNegativeInteger(value.workingAgents) ||
				!positiveInteger(value.maxWorking)
			) {
				return { kind: "unknown" };
			}
			return {
				kind: "computer_busy",
				workingAgents: value.workingAgents,
				maxWorking: value.maxWorking,
				loadCritical: value.loadCritical === true,
				memoryCritical: value.memoryCritical === true,
			};
		case "usage_limit":
			return {
				kind: "usage_limit",
				providerId: nullableString(value.providerId),
				accountName: nullableString(value.accountName),
				resetsAtMs: nullableInteger(value.resetsAtMs),
				fromLaunch: value.fromLaunch === true,
			};
		case "sign_in_required":
			return {
				kind: "sign_in_required",
				providerId: nullableString(value.providerId),
				accountName: nullableString(value.accountName),
				fromLaunch: value.fromLaunch === true,
			};
		case "account_removed":
			return nonEmptyString(value.providerId)
				? {
						kind: "account_removed",
						providerId: value.providerId,
						accountName: nullableString(value.accountName),
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		case "permission_removed":
			return nonEmptyString(value.providerId)
				? { kind: "permission_removed", providerId: value.providerId }
				: { kind: "unknown" };
		case "model_unavailable":
			return nonEmptyString(value.providerId)
				? {
						kind: "model_unavailable",
						providerId: value.providerId,
						model: nullableString(value.model),
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		case "folder_unavailable":
			return {
				kind: "folder_unavailable",
				trustRequired: value.trustRequired === true,
				fromLaunch: value.fromLaunch === true,
			};
		case "start_blocked":
			return nonEmptyString(value.code)
				? {
						kind: "start_blocked",
						code: value.code,
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		default:
			return { kind: "unknown" };
	}
}

function parseRoom(raw: unknown): PhoneComputerRoom | null {
	const value = asRecord(raw);
	if (!value) return null;
	const {
		workingAgents,
		maxWorking,
		configuredMaxWorking,
		autoMaxWorking,
		loadLevel,
		memoryLevel,
	} = value;
	const configured =
		configuredMaxWorking === null || configuredMaxWorking === undefined
			? null
			: positiveInteger(configuredMaxWorking)
				? configuredMaxWorking
				: undefined;
	if (
		!nonNegativeInteger(workingAgents) ||
		!positiveInteger(maxWorking) ||
		configured === undefined ||
		!positiveInteger(autoMaxWorking) ||
		typeof loadLevel !== "string" ||
		typeof memoryLevel !== "string"
	) {
		return null;
	}
	return {
		workingAgents,
		maxWorking,
		configuredMaxWorking: configured,
		autoMaxWorking,
		loadLevel,
		memoryLevel,
	};
}

function parseSummary(raw: unknown): PhoneQueuedStartSummary {
	const value = asRecord(raw);
	if (
		!value ||
		!nonEmptyString(value.queueId) ||
		!nonEmptyString(value.idempotencyKey) ||
		!nonNegativeInteger(value.position) ||
		typeof value.title !== "string" ||
		typeof value.notePreview !== "string" ||
		!nonNegativeInteger(value.createdAtMs) ||
		!nonNegativeInteger(value.updatedAtMs) ||
		typeof value.canStartNow !== "boolean"
	) {
		throw new Error("Invalid queued item");
	}
	return {
		queueId: value.queueId,
		idempotencyKey: value.idempotencyKey,
		position: value.position,
		title: value.title,
		projectName: nullableString(value.projectName),
		providerId: nullableString(value.providerId),
		accountName: nullableString(value.accountName),
		model: nullableString(value.model),
		effort: nullableString(value.effort),
		permissionMode: nullableString(value.permissionMode),
		notePreview: value.notePreview,
		createdAtMs: value.createdAtMs,
		updatedAtMs: value.updatedAtMs,
		waitReason: parsePhoneQueueWaitReason(value.waitReason),
		canStartNow: value.canStartNow,
		unreadable: value.unreadable === true,
	};
}

function parseSummaryOrNull(raw: unknown): PhoneQueuedStartSummary | null {
	try {
		return parseSummary(raw);
	} catch {
		const value = asRecord(raw);
		if (
			!value ||
			!nonEmptyString(value.queueId) ||
			!nonNegativeInteger(value.position) ||
			typeof value.title !== "string" ||
			!nonNegativeInteger(value.createdAtMs)
		) {
			return null;
		}
		return {
			queueId: value.queueId,
			idempotencyKey: asNonEmptyString(value.idempotencyKey) ?? value.queueId,
			position: value.position,
			title: value.title,
			projectName: nullableString(value.projectName),
			providerId: nullableString(value.providerId),
			accountName: nullableString(value.accountName),
			model: nullableString(value.model),
			effort: nullableString(value.effort),
			permissionMode: nullableString(value.permissionMode),
			notePreview: typeof value.notePreview === "string" ? value.notePreview : "",
			createdAtMs: value.createdAtMs,
			updatedAtMs: nonNegativeInteger(value.updatedAtMs)
				? value.updatedAtMs
				: value.createdAtMs,
			waitReason: {
				kind: "start_blocked",
				code: "agent_start_queue_unreadable_row",
				fromLaunch: false,
			},
			canStartNow: false,
			unreadable: true,
		};
	}
}

function parseSummaryList(rawItems: readonly unknown[]): PhoneQueuedStartSummary[] {
	const items: PhoneQueuedStartSummary[] = [];
	for (const raw of rawItems) {
		const parsed = parseSummaryOrNull(raw);
		if (parsed) items.push(parsed);
	}
	return items;
}

export function parsePhoneQueueList(raw: unknown): PhoneQueueListResult {
	const value = asRecord(raw);
	if (value?.schemaVersion !== 1 || !Array.isArray(value.items)) {
		throw new Error("Invalid queue list");
	}
	return {
		items: parseSummaryList(value.items),
		room: parseRoom(value.room),
	};
}

export function parsePhoneQueueDetail(raw: unknown): PhoneQueueDetailResult {
	const value = asRecord(raw);
	const item = asRecord(value?.item);
	if (value?.schemaVersion !== 1 || !item || typeof item.note !== "string") {
		throw new Error("Invalid queue detail");
	}
	return {
		item: { ...parseSummary(item), note: item.note },
		room: parseRoom(value.room),
	};
}

export function parsePhoneQueueStartNow(raw: unknown): PhoneQueueStartNowResult {
	const value = asRecord(raw);
	if (value?.schemaVersion !== 1 || !nonEmptyString(value.queueId)) {
		throw new Error("Invalid queue start now");
	}
	const agentId = asNonEmptyString(value.agentId);
	const operationId = asNonEmptyString(value.operationId);
	const folderQuestion = asNonEmptyString(value.folderQuestion);
	return {
		queueId: value.queueId,
		alreadyStarted: value.alreadyStarted === true,
		...(agentId ? { agentId } : {}),
		...(operationId ? { operationId } : {}),
		...(folderQuestion ? { folderQuestion } : {}),
	};
}

export function parsePhoneQueueReorder(raw: unknown): PhoneQueueReorderResult {
	const value = asRecord(raw);
	if (
		value?.schemaVersion !== 1 ||
		!nonEmptyString(value.queueId) ||
		!positiveInteger(value.position) ||
		!Array.isArray(value.items)
	) {
		throw new Error("Invalid queue reorder");
	}
	return {
		queueId: value.queueId,
		position: value.position,
		items: parseSummaryList(value.items),
	};
}

export function parsePhoneQueueRemove(raw: unknown): PhoneQueueRemoveResult {
	const value = asRecord(raw);
	if (value?.schemaVersion !== 1 || !nonEmptyString(value.queueId)) {
		throw new Error("Invalid queue remove");
	}
	const undoToken = asNonEmptyString(value.undoToken);
	return {
		queueId: value.queueId,
		removed: parseSummary(value.removed),
		...(undoToken ? { undoToken } : {}),
	};
}

export function parsePhoneQueueUndo(raw: unknown): PhoneQueueUndoResult {
	const value = asRecord(raw);
	if (value?.schemaVersion !== 1) {
		throw new Error("Invalid queue undo");
	}
	if (value.alreadyStarted === true) {
		if (
			!nonEmptyString(value.queueId) ||
			!nonEmptyString(value.agentId) ||
			!nonEmptyString(value.operationId)
		) {
			throw new Error("Invalid queue undo");
		}
		return {
			kind: "already_started",
			queueId: value.queueId,
			agentId: value.agentId,
			operationId: value.operationId,
		};
	}
	return {
		kind: "queued",
		item: parseSummary(value.item),
		room: parseRoom(value.room),
	};
}

/** Whether a start on Auto waits only until its computer has checked the
 * accounts it could take (#4605). The computer asks again by itself. With
 * `fromLaunch` it was launched, so it's a failed start like any other. */
function waitsForAccountCheck(reason: PhoneQueuedStartWaitReason): boolean {
	return (
		reason.kind === "start_blocked" &&
		reason.code === "agent_spawn_provider_checking" &&
		!reason.fromLaunch
	);
}

/** Whether Start now is offered for a waiting item: disabled when waiting on an
 * account usage limit, when an account/model/permission must be replaced on the
 * computer, or on unreadable/permanent blocks. */
export function canStartPhoneQueuedItemNow(
	item: Pick<PhoneQueuedStartSummary, "canStartNow" | "waitReason" | "unreadable">,
): boolean {
	if (item.unreadable) return false;
	const reason = item.waitReason;
	if (!reason) return item.canStartNow;
	switch (reason.kind) {
		case "computer_busy":
		case "unknown":
			return item.canStartNow;
		case "usage_limit":
		case "account_removed":
		case "permission_removed":
		case "model_unavailable":
			return false;
		case "folder_unavailable":
			return item.canStartNow && reason.fromLaunch;
		case "start_blocked":
			return (
				item.canStartNow &&
				(reason.fromLaunch ||
					waitsForAccountCheck(reason) ||
					reason.code === "not_installed" ||
					reason.code === "agent_spawn_no_provider_room")
			);
		case "sign_in_required":
			return item.canStartNow && reason.fromLaunch;
	}
}

export function isPhoneQueueWarningReason(
	reason: PhoneQueuedStartWaitReason | null,
): boolean {
	if (!reason) return false;
	switch (reason.kind) {
		case "account_removed":
		case "permission_removed":
		case "model_unavailable":
		case "sign_in_required":
		case "folder_unavailable":
			return true;
		case "start_blocked":
			return !waitsForAccountCheck(reason);
		default:
			return false;
	}
}

export function phoneQueueProviderLabel(providerId: string | null): string | null {
	if (!providerId) return null;
	if (providerId === "auto") return t("work.queue.providerAuto");
	if (providerId in PROVIDERS) {
		return PROVIDERS[providerId as keyof typeof PROVIDERS].label;
	}
	return providerId;
}

export function phoneQueuePermissionLabel(mode: string | null): string | null {
	if (!mode) return null;
	if (
		mode === "require_approvals" ||
		mode === "auto_edit" ||
		mode === "bypass_approvals"
	) {
		return t(`new.permission.${mode}`);
	}
	return mode;
}

function accountTargetLabel(
	providerId: string | null,
	accountName: string | null,
): string | null {
	const provider = phoneQueueProviderLabel(providerId);
	if (provider && accountName) return `${provider} (${accountName})`;
	return accountName ?? provider;
}

export function formatPhoneQueueAddedTime(
	createdAtMs: number,
	nowMs: number,
	language: string = currentLanguage(),
): string {
	return dayAndClockIn(language, createdAtMs, nowMs);
}

/** Complete wait-reason sentence for the phone. Every computer-scoped reason
 * names the paired computer (`computer`) rather than saying "this computer".
 * Rows pass `"row"` so working-limit holds keep the short sentence without
 * repeating detail-sheet actions on every row. */
export function formatPhoneQueueWaitReason(
	reason: PhoneQueuedStartWaitReason | null,
	computer: string,
	nowMs: number,
	providerId: string | null = null,
	language: string = currentLanguage(),
	isServer = false,
	surface: "detail" | "row" = "detail",
): string {
	const provider =
		phoneQueueProviderLabel(providerId) ?? t("work.queue.providerFallback");
	if (!reason) return t("work.queue.reason.waiting");
	switch (reason.kind) {
		case "computer_busy":
			if (reason.memoryCritical) {
				return t("work.queue.reason.memoryBusy", { computer });
			}
			if (reason.loadCritical) {
				return t("work.queue.reason.loadBusy", { computer });
			}
			if (surface === "row") {
				return t("work.queue.reason.computerBusy", {
					computer,
					working: reason.workingAgents,
					limit: reason.maxWorking,
				});
			}
			return t(
				isServer ? "work.queue.reason.workingLimitOnServer" : "work.queue.reason.workingLimit",
				{ computer, working: reason.workingAgents, limit: reason.maxWorking },
			);
		case "usage_limit": {
			const target = accountTargetLabel(reason.providerId, reason.accountName);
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
			const target = accountTargetLabel(reason.providerId, reason.accountName);
			return target
				? t("work.queue.reason.signInNamed", { target, computer })
				: t("work.queue.reason.signIn", { computer });
		}
		case "account_removed":
			return reason.accountName
				? t("work.queue.reason.accountRemovedNamed", {
						account: reason.accountName,
						computer,
					})
				: t("work.queue.reason.accountRemoved", { computer });
		case "permission_removed":
			return t("work.queue.reason.permissionRemoved", { computer });
		case "model_unavailable":
			return reason.model
				? t("work.queue.reason.modelUnavailableNamed", {
						model: reason.model,
						computer,
					})
				: t("work.queue.reason.modelUnavailable", { computer });
		case "folder_unavailable":
			if (reason.trustRequired) {
				return t("work.queue.reason.folderTrust", { provider });
			}
			return t("work.queue.reason.folderMissing", { computer });
		case "start_blocked":
			if (reason.code === "agent_start_queue_unreadable_row") {
				return t("work.queue.reason.unreadable", { computer });
			}
			if (reason.code === "not_installed") {
				return t("work.queue.reason.notInstalled", { provider, computer });
			}
			if (waitsForAccountCheck(reason)) {
				return t("work.queue.reason.checkingAccounts", { computer });
			}
			return t("work.queue.reason.startBlocked");
		case "unknown":
			return t("work.queue.reason.waiting");
	}
}

/** Groups waiting starts by paired computer when more than one computer has
 * waiting starts so two `#1` rows never appear in one flat list. When only one
 * computer has waiting starts, returns one group with no sub-heading. */
export function groupPhoneQueuedEntries(
	entries: readonly PhoneQueuedEntry[],
): readonly PhoneQueuedPlaceGroup[] {
	if (entries.length === 0) return [];
	const byHub = new Map<string, PhoneQueuedEntry[]>();
	for (const entry of entries) {
		const bucket = byHub.get(entry.hubId);
		if (bucket) bucket.push(entry);
		else byHub.set(entry.hubId, [entry]);
	}
	const hubIds = [...byHub.keys()].sort((a, b) => {
		const left = byHub.get(a)?.[0];
		const right = byHub.get(b)?.[0];
		const byLabel = (left?.computer ?? "").localeCompare(right?.computer ?? "");
		return byLabel !== 0 ? byLabel : a.localeCompare(b);
	});
	const multiple = hubIds.length > 1;
	return hubIds.map((hubId) => {
		const group = byHub.get(hubId) ?? [];
		return {
			hubId,
			heading: multiple ? (group[0]?.computer ?? hubId) : null,
			entries: group,
		};
	});
}

export function phoneQueueMatchesSearch(
	entry: PhoneQueuedEntry,
	search: WorkSearch,
): boolean {
	if (search.scope) {
		if (search.scope.kind !== "computer") return false;
		if (entry.computer !== search.scope.label) return false;
	}
	const words = search.query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
	if (words.length === 0) return true;
	const { item } = entry;
	const haystack = [
		item.title,
		item.projectName,
		item.accountName,
		item.providerId,
		phoneQueueProviderLabel(item.providerId),
		item.notePreview,
		entry.computer,
	]
		.filter((part): part is string => typeof part === "string" && part.length > 0)
		.join("\n")
		.toLocaleLowerCase();
	return words.every((word) => haystack.includes(word));
}
