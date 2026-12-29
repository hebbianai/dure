import {
	isProviderEffortSelection,
	isProviderModelSelection,
} from "../../../../cli/lib/contracts/provider-launch-selection.mjs";

// Quick-dispatch intent journal: the overlay fsyncs before closing; boot resume
// re-runs whatever is still pending. Attachments are already durable files (Task 8); this
// journal stores their absolute paths, not bytes.
//
// Envelope/verify pattern copied from src/lib/workflows/delegateOnce.ts:16-18,345-362 — same
// schemaVersion envelope, byte-size guard, setItem + read-back verify (throw on mismatch), and
// strict shape validation on read that drops the whole set on any malformed envelope. Errors
// here are internal codes (not user-facing at this layer, matching this cluster's own
// quickDispatchNaming.ts precedent), so no t() catalog entries are needed.

import type { DureAgentRunPermissionOverrideV1 } from "@/lib/ipc/dureAgentRun";
import { serverSignInRefusalKey } from "@/lib/agents/serverSignIn";
import { supportsCanonicalAgentName } from "@/lib/agents/agentName";
import { isAgentCredentialReferenceV1 } from "@/lib/agents/chat/agentConversationContract";
import { nonNegativeInteger, asRecord as record } from "@/lib/payloadGuards";
import {
	clientStorage,
	isNativeClientStorageActive,
} from "@/lib/persistence/clientStorage";
import { inDurableTurn } from "@/lib/persistence/durableWriteCoordinator";
import { PROVIDERS, type Provider } from "@/types";

const STORAGE_KEY = "dure:quick-dispatch-intents:v1";
const MAX_INTENTS = 16;
const MAX_STORAGE_BYTES = 256 * 1024;
const INTENT_ID = /^qd_[a-f0-9]{32}$/;
const MAX_PROMPT_BYTES = 16 * 1024; // matches the prompt cap in quickDispatchPrompt.ts
const MAX_PATH_BYTES = 4096; // matches delegateOnce's worktreePath bound
const MAX_NAME_BYTES = 512; // matches delegateOnce's displayName bound
const MAX_SETUP_COMMAND_BYTES = 4 * 1024;
// Matches addAgentCanonicalRun.ts's GIT_OBJECT_ID — a resolved base ref is
// always a full commit SHA (sha1 or sha256).
const GIT_COMMIT_SHA = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;

export interface QuickDispatchIntentStorage {
	getItem(key: string): string | null;
	setItem(key: string, value: string): void;
	removeItem(key: string): void;
}

export interface QuickDispatchIntentFailureV1 {
	code: string;
	message: string;
	atMs: number;
	/** Set when the agent already started and replaying the dispatch risks
	 *  sending the initial prompt twice (e.g. `prompt_delivery_uncertain`). */
	doNotReplay?: true;
}

const NON_RETRYABLE_QUICK_DISPATCH_FAILURE_CODES = new Set([
	"agent_run_prompt_uncertain",
	"agent_spawn_prompt_uncertain",
	"agent_spawn_prompt_unanswered",
	"agent_spawn_prompt_behind_workspace_trust",
	"agent_spawn_prompt_behind_login",
	"agent_spawn_prompt_behind_code_mode",
	"agent_spawn_prompt_behind_hook_review",
	"agent_spawn_prompt_held",
]);

/** Whether the quick-dispatch banner may offer "Try again" for this failure.
 *  False when the agent already started with an unconfirmed prompt. */
export function canRetryQuickDispatchFailure(
	failure: QuickDispatchIntentFailureV1 | undefined,
): boolean {
	if (!failure) return true;
	if (failure.doNotReplay) return false;
	return !NON_RETRYABLE_QUICK_DISPATCH_FAILURE_CODES.has(failure.code);
}

export interface QuickDispatchRemoteTarget {
	hostId: string;
	path: string;
	host: string;
	port: number;
	user: string;
	registrationGeneration: string | null;
	sshConfigAlias: string | null;
}

export interface QuickDispatchIntentV1 {
	schemaVersion: 1;
	intentId: string;
	createdAtMs: number;
	promptText: string;
	attachmentPaths: readonly string[];
	projectId: string;
	remoteTarget?: QuickDispatchRemoteTarget;
	providerId: Provider;
	/** Exact non-secret credential profile selected at compose time. Missing
	 * means a journal record written before credential selection shipped. */
	accountId?: string | null;
	model: string | null;
	/** Reasoning-effort selection. Present only when the user picked one,
	 *  so pre-effort journal records stay valid. */
	effort?: string;
	typedName: string | null;
	/** One-run choices; absence preserves the legacy backend/setup defaults. */
	permissionOverride?: DureAgentRunPermissionOverrideV1;
	runSetup?: boolean;
	/** Absent on legacy intents, which retain worktree creation on resume. */
	useWorktree?: boolean;
	/** A resolved slug is pinned before the destructive spawn boundary. */
	resolvedName?: string;
	/** Exact commit reused even if the selected ref has moved; null for project-root runs. */
	resolvedBaseSha?: string | null;
	/** Final wrapped setup command. Undefined means a legacy unresolved record;
	 * null means the exact decision was to run no setup command. */
	resolvedSetupCommand?: string | null;
	/** Who starts the agent, written before anything starts. An attempt that
	 * finds otherwise would start a second one. */
	startedBy?: QuickDispatchStarter;
	state: "pending" | "failed";
	failure?: QuickDispatchIntentFailureV1;
}

/** The backend of the project's computer, or the app itself over its SSH
 * Host's Hmux. */
export type QuickDispatchStarter = "backend" | "app";

export interface NewQuickDispatchIntent {
	/** Work starts at the current HEAD, even if the branch moves before resume. */
	resolvedBaseSha?: string;
	promptText: string;
	attachmentPaths: readonly string[];
	projectId: string;
	remoteTarget?: QuickDispatchRemoteTarget;
	providerId: Provider;
	accountId: string | null;
	model: string | null;
	effort: string | null;
	typedName: string | null;
	permissionOverride?: DureAgentRunPermissionOverrideV1;
	runSetup?: boolean;
	/** Absent on legacy intents, which retain worktree creation on resume. */
	useWorktree?: boolean;
}

function browserStorage(): QuickDispatchIntentStorage | undefined {
	if (isNativeClientStorageActive()) return clientStorage;
	if (typeof globalThis.localStorage === "undefined") return undefined;
	return clientStorage;
}

function exactKeys(
	value: Record<string, unknown>,
	keys: readonly string[],
): boolean {
	const observed = Object.keys(value);
	return (
		observed.length === keys.length &&
		keys.every((key) => observed.includes(key))
	);
}

function boundedText(value: unknown, maximumBytes: number): value is string {
	if (typeof value !== "string" || value.length === 0) return false;
	if (new TextEncoder().encode(value).length > maximumBytes) return false;
	return [...value].every((character) => {
		const code = character.charCodeAt(0);
		return (
			(code >= 32 && code !== 127) || character === "\n" || character === "\t"
		);
	});
}

/** `value` without what the journal refuses, cut to `maximum` characters. */
const journalText = (value: string, maximum: number): string =>
	[...value.replace(/\r\n?/g, "\n")]
		.filter((character) => boundedText(character, 4))
		.slice(0, maximum)
		.join("");

function boundedPath(value: unknown, maximumBytes: number): value is string {
	return (
		boundedText(value, maximumBytes) &&
		(value as string).startsWith("/") &&
		!(value as string).includes("\n") &&
		!(value as string).includes("\t")
	);
}

function nullableText(
	value: unknown,
	maximumBytes: number,
): value is string | null {
	return value === null || boundedText(value, maximumBytes);
}

/** Like `boundedText`, but an empty string is valid when `allowEmpty` is set —
 *  F3: attachment-only dispatch (empty task text, at least one attachment) is
 *  allowed, so `promptText` alone may be empty exactly when there is at least
 *  one attachment to carry the request. */
function boundedPromptText(
	value: unknown,
	maximumBytes: number,
	allowEmpty: boolean,
): value is string {
	if (typeof value !== "string") return false;
	if (value.length === 0) return allowEmpty;
	return boundedText(value, maximumBytes);
}

function validModel(value: unknown): value is string | null {
	return (
		value === null ||
		(typeof value === "string" && isProviderModelSelection(value))
	);
}

function validResolvedName(value: unknown): value is string {
	return typeof value === "string" && supportsCanonicalAgentName(value);
}

function validResolvedBaseSha(value: unknown): value is string {
	return typeof value === "string" && GIT_COMMIT_SHA.test(value);
}

function validFailure(value: unknown): value is QuickDispatchIntentFailureV1 {
	const candidate = record(value);
	return (
		!!candidate &&
		exactKeys(candidate, [
			"code",
			"message",
			"atMs",
			...(candidate.doNotReplay === undefined ? [] : ["doNotReplay"]),
		]) &&
		boundedText(candidate.code, 256) &&
		boundedText(candidate.message, 4096) &&
		nonNegativeInteger(candidate.atMs) &&
		(candidate.doNotReplay === undefined || candidate.doNotReplay === true)
	);
}

function validRemoteTarget(value: unknown): value is QuickDispatchRemoteTarget {
	const target = record(value);
	return !!target && exactKeys(target, ["hostId", "path", "host", "port", "user", "registrationGeneration", "sshConfigAlias"]) &&
		boundedText(target.hostId, 256) && boundedPath(target.path, MAX_PATH_BYTES) &&
		boundedText(target.host, 512) && boundedText(target.user, 256) &&
		Number.isInteger(target.port) && Number(target.port) > 0 && Number(target.port) <= 65535 &&
		nullableText(target.registrationGeneration, 256) && nullableText(target.sshConfigAlias, 512);
}

function validIntent(value: unknown): value is QuickDispatchIntentV1 {
	const candidate = record(value);
	if (!candidate) return false;
	const rootKeys = [
		"schemaVersion",
		"intentId",
		"createdAtMs",
		"promptText",
		"attachmentPaths",
		"projectId",
		...(candidate.remoteTarget === undefined ? [] : ["remoteTarget"]),
		"providerId",
		...(candidate.accountId === undefined ? [] : ["accountId"]),
		"model",
		...(candidate.effort === undefined ? [] : ["effort"]),
		"typedName",
		...(candidate.permissionOverride === undefined
			? []
			: ["permissionOverride"]),
		...(candidate.runSetup === undefined ? [] : ["runSetup"]),
		...(candidate.useWorktree === undefined ? [] : ["useWorktree"]),
		"state",
		...(candidate.resolvedName === undefined ? [] : ["resolvedName"]),
		...(candidate.resolvedBaseSha === undefined ? [] : ["resolvedBaseSha"]),
		...(candidate.resolvedSetupCommand === undefined
			? []
			: ["resolvedSetupCommand"]),
		...(candidate.startedBy === undefined ? [] : ["startedBy"]),
		...(candidate.failure === undefined ? [] : ["failure"]),
	];
	// F3: promptText alone may be empty exactly when at least one attachment
	// is present — the assembled prompt (buildQuickDispatchPrompt) is then
	// non-empty from the attachment reference lines alone.
	const attachmentPathsValid =
		Array.isArray(candidate.attachmentPaths) &&
		candidate.attachmentPaths.every((path) =>
			boundedPath(path, MAX_PATH_BYTES),
		);
	const hasAttachments =
		attachmentPathsValid &&
		(candidate.attachmentPaths as readonly unknown[]).length > 0;
	// v1 records written by earlier builds may contain only one or two of the
	// resolution fields. Keep them readable, then pin fills the missing fields
	// without replacing an already-owned value.
	const resolutionValid =
		(candidate.resolvedName === undefined ||
			validResolvedName(candidate.resolvedName)) &&
		(candidate.resolvedBaseSha === undefined ||
			(candidate.useWorktree === false
				? candidate.resolvedBaseSha === null
				: validResolvedBaseSha(candidate.resolvedBaseSha))) &&
		(candidate.resolvedSetupCommand === undefined ||
			candidate.resolvedSetupCommand === null ||
			(candidate.useWorktree !== false &&
				boundedText(candidate.resolvedSetupCommand, MAX_SETUP_COMMAND_BYTES)));
	return (
		candidate.schemaVersion === 1 &&
		exactKeys(candidate, rootKeys) &&
		typeof candidate.intentId === "string" &&
		INTENT_ID.test(candidate.intentId) &&
		nonNegativeInteger(candidate.createdAtMs) &&
		boundedPromptText(candidate.promptText, MAX_PROMPT_BYTES, hasAttachments) &&
		attachmentPathsValid &&
		boundedText(candidate.projectId, 256) &&
		(candidate.remoteTarget === undefined || validRemoteTarget(candidate.remoteTarget)) &&
		typeof candidate.providerId === "string" &&
		Object.keys(PROVIDERS).includes(candidate.providerId) &&
		(candidate.accountId === undefined ||
			candidate.accountId === null ||
			isAgentCredentialReferenceV1(candidate.accountId)) &&
		validModel(candidate.model) &&
		(candidate.effort === undefined ||
			(typeof candidate.effort === "string" &&
				isProviderEffortSelection(candidate.effort))) &&
		nullableText(candidate.typedName, MAX_NAME_BYTES) &&
		(candidate.permissionOverride === undefined ||
			candidate.permissionOverride === "require_approvals" ||
			candidate.permissionOverride === "auto_edit" ||
			candidate.permissionOverride === "bypass_approvals") &&
		(candidate.runSetup === undefined ||
			typeof candidate.runSetup === "boolean") &&
		(candidate.useWorktree === undefined ||
			typeof candidate.useWorktree === "boolean") &&
		resolutionValid &&
		(candidate.startedBy === undefined ||
			candidate.startedBy === "backend" ||
			candidate.startedBy === "app") &&
		(candidate.state === "pending" || candidate.state === "failed") &&
		(candidate.state === "pending"
			? candidate.failure === undefined
			: validFailure(candidate.failure))
	);
}

function loadIntents(storage = browserStorage()): QuickDispatchIntentV1[] {
	if (!storage) return [];
	const raw = storage.getItem(STORAGE_KEY);
	if (!raw) return [];
	if (new TextEncoder().encode(raw).length > MAX_STORAGE_BYTES) return [];
	let parsed: unknown;
	try {
		parsed = JSON.parse(raw);
	} catch {
		return [];
	}
	const journal = record(parsed);
	if (
		journal?.schemaVersion !== 1 ||
		!exactKeys(journal, ["schemaVersion", "intents"]) ||
		!Array.isArray(journal.intents) ||
		journal.intents.length > MAX_INTENTS ||
		!journal.intents.every(validIntent)
	) {
		return [];
	}
	const ids = new Set<string>();
	for (const intent of journal.intents) {
		if (ids.has(intent.intentId)) return [];
		ids.add(intent.intentId);
	}
	return journal.intents;
}

function saveIntents(
	intents: readonly QuickDispatchIntentV1[],
	storage = browserStorage(),
): void {
	if (!storage) throw new Error("quick_dispatch_intent_storage_unavailable");
	if (intents.length === 0) {
		storage.removeItem(STORAGE_KEY);
		notifyIntentsChanged();
		return;
	}
	const bounded = intents.slice(-MAX_INTENTS);
	const serialized = JSON.stringify({ schemaVersion: 1, intents: bounded });
	if (new TextEncoder().encode(serialized).length > MAX_STORAGE_BYTES) {
		throw new Error("quick_dispatch_intent_too_large");
	}
	storage.setItem(STORAGE_KEY, serialized);
	if (storage.getItem(STORAGE_KEY) !== serialized) {
		throw new Error("quick_dispatch_intent_commit_failed");
	}
	notifyIntentsChanged();
}

const CHANGED_EVENT = "dure:quick-dispatch-intents-changed";

/** Other windows hear of a write by the storage event; this one doesn't. */
function notifyIntentsChanged(): void {
	globalThis.window?.dispatchEvent(new Event(CHANGED_EVENT));
}

/** Calls `listener` after any window changed the journal. */
export function subscribeQuickDispatchIntents(listener: () => void): () => void {
	const onStorage = (event: StorageEvent) => {
		// A null key says that the whole storage was cleared.
		if (event.key === STORAGE_KEY || event.key === null) listener();
	};
	window.addEventListener("storage", onStorage);
	window.addEventListener(CHANGED_EVENT, listener);
	return () => {
		window.removeEventListener("storage", onStorage);
		window.removeEventListener(CHANGED_EVENT, listener);
	};
}

let snapshot: { raw: string | null; intents: readonly QuickDispatchIntentV1[] } = {
	raw: null,
	intents: [],
};

/** The journal, as the same object until it changes. */
export function quickDispatchIntentsSnapshot(): readonly QuickDispatchIntentV1[] {
	const raw = browserStorage()?.getItem(STORAGE_KEY) ?? null;
	if (raw !== snapshot.raw) snapshot = { raw, intents: loadIntents() };
	return snapshot.intents;
}

/** `qd_` + 32 lowercase hex chars — satisfies the Rust intent-id rule
 *  (`[A-Za-z0-9_-]{1,64}`, src-tauri/src/dropped_files.rs `valid_intent_id`).
 *  Mirrors src/lib/workspace/workspaceImportControl.ts's `planToken()`:
 *  `crypto.getRandomValues` hex-encoded, not `crypto.randomUUID`. */
export function newQuickDispatchIntentId(): string {
	const bytes = crypto.getRandomValues(new Uint8Array(16));
	return `qd_${[...bytes].map((value) => value.toString(16).padStart(2, "0")).join("")}`;
}

export function readQuickDispatchIntents(
	storage = browserStorage(),
): QuickDispatchIntentV1[] {
	return loadIntents(storage);
}

/** F4: `intentId` lets a caller that already minted an id for a correlated
 *  side effect (the overlay saves attachments to a directory named after the
 *  intent id before the intent itself exists) reuse that exact id instead of
 *  a fresh one being minted here — otherwise the on-disk attachment
 *  directory never correlates with the journaled intent. Omit it to mint a
 *  new id as before; a supplied id must match the same shape a minted one
 *  would (`qd_` + 32 lowercase hex chars). */
export const beginQuickDispatchIntent = inDurableTurn(STORAGE_KEY, (
	input: NewQuickDispatchIntent,
	intentId?: string,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
	// The editor may have changed while another window held the turn.
	stillCurrent?: () => boolean,
): QuickDispatchIntentV1 => {
	if ((stillCurrent && !stillCurrent()) || (intentId !== undefined && !INTENT_ID.test(intentId))) {
		throw new Error("quick_dispatch_intent_invalid_input");
	}
	const intents = loadIntents(storage);
	const intent: QuickDispatchIntentV1 = {
		schemaVersion: 1,
		intentId: intentId ?? newQuickDispatchIntentId(),
		createdAtMs: Date.now(),
		promptText: input.promptText,
		attachmentPaths: input.attachmentPaths,
		projectId: input.projectId,
		...(input.remoteTarget ? { remoteTarget: input.remoteTarget } : {}),
		providerId: input.providerId,
		accountId: input.accountId,
		model: input.model,
		...(input.effort === null ? {} : { effort: input.effort }),
		typedName: input.typedName,
		...(input.resolvedBaseSha === undefined ? {} : { resolvedBaseSha: input.resolvedBaseSha }),
		...(input.permissionOverride === undefined
			? {}
			: { permissionOverride: input.permissionOverride }),
		...(input.runSetup === undefined ? {} : { runSetup: input.runSetup }),
		...(input.useWorktree === undefined ? {} : { useWorktree: input.useWorktree }),
		state: "pending",
	};
	if (!validIntent(intent) || intents.some((one) => one.intentId === intent.intentId)) {
		throw new Error("quick_dispatch_intent_invalid_input");
	}
	// A full journal forgets the oldest failure first, and a start under way
	// only when there is none.
	const kept = [...intents];
	while (kept.length >= MAX_INTENTS) {
		kept.splice(Math.max(0, kept.findIndex(({ state }) => state === "failed")), 1);
	}
	saveIntents([...kept, intent], storage);
	return intent;
});

export const completeQuickDispatchIntent = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
	expected?: QuickDispatchIntentV1,
): void => {
	const intents = loadIntents(storage);
	if (expected && !sameFailure(intents.find((one) => one.intentId === intentId), expected)) return;
	saveIntents(
		intents.filter((intent) => intent.intentId !== intentId),
		storage,
	);
});

export const failQuickDispatchIntent = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	failure: QuickDispatchIntentFailureV1,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
): void => {
	const intents = loadIntents(storage);
	const current = intents.find((intent) => intent.intentId === intentId);
	if (!current) throw new Error("quick_dispatch_intent_not_found");
	const code = journalText(failure.code, 256) || "quick_dispatch_failed";
	const normalizedFailure: QuickDispatchIntentFailureV1 = {
		code,
		// A failure is never refused for its words, or its start would look as
		// if it went on for good.
		message: journalText(failure.message, 1000) || code,
		atMs: failure.atMs,
		...(failure.doNotReplay === undefined ? {} : { doNotReplay: failure.doNotReplay }),
	};
	const updated: QuickDispatchIntentV1 = {
		...current,
		state: "failed",
		failure: normalizedFailure,
	};
	if (!validIntent(updated)) {
		throw new Error("quick_dispatch_intent_invalid_input");
	}
	saveIntents(
		intents.map((intent) => (intent.intentId === intentId ? updated : intent)),
		storage,
	);
});

/** Hand a failed start back to the editor only while it still has room
 * for it. A retry in another window may already own it again. */
export const takeFailedQuickDispatchIntent = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	canTake: () => boolean,
	restore: (failure: QuickDispatchIntentFailureV1) => void,
): void => {
	const intents = loadIntents();
	const current = intents.find((one) => one.intentId === intentId);
	if (
		!current?.failure ||
		current.startedBy === "backend" ||
		!canRetryQuickDispatchFailure(current.failure) ||
		!canTake()
	) return;
	saveIntents(intents.filter((one) => one !== current));
	restore(current.failure);
});

/** Only this refusal leaves an editable message for a registered agent. */
export function waitingForServerSignIn(intent: QuickDispatchIntentV1): boolean {
	return (
		intent.state === "failed" &&
		intent.startedBy === "app" &&
		serverSignInRefusalKey(intent.failure?.code) !== undefined &&
		canRetryQuickDispatchFailure(intent.failure)
	);
}

function sameFailure(current: QuickDispatchIntentV1 | undefined, expected: QuickDispatchIntentV1): boolean {
	return (
		current?.state === "failed" &&
		current.intentId === expected.intentId &&
		current.createdAtMs === expected.createdAtMs &&
		current.failure?.atMs === expected.failure?.atMs &&
		current.failure?.code === expected.failure?.code
	);
}

/** The failure the editor showed has already been taken up or dismissed. */
export class QuickDispatchIntentChanged extends Error {}

interface SignInMessage {
	expected: QuickDispatchIntentV1;
	promptText: string;
	attachmentPaths: readonly string[];
	stillCurrent(): boolean;
}

/** Takes a failed start up again: it is under way from now on, for every
 *  window. One that is under way stays as it is. */
export const reopenQuickDispatchIntent = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
	edit?: SignInMessage,
): QuickDispatchIntentV1 => {
	const intents = loadIntents(storage);
	const current = intents.find((intent) => intent.intentId === intentId);
	// Compare and replace under the journal lock. An upload may have taken
	// long enough for another window to retry (and even fail again).
	if (edit && (!sameFailure(current, edit.expected) || !edit.stillCurrent()))
		throw new QuickDispatchIntentChanged("quick_dispatch_intent_changed");
	if (!current) throw new Error("quick_dispatch_intent_not_found");
	if (Boolean(edit) !== waitingForServerSignIn(current)) throw new Error("quick_dispatch_intent_invalid_input");
	if (current.state === "pending") return current;
	if (!canRetryQuickDispatchFailure(current.failure))
		throw new Error("quick_dispatch_intent_not_replayable");
	const { failure: _failure, ...request } = current;
	const reopened: QuickDispatchIntentV1 = {
		...request,
		...(edit && { promptText: edit.promptText, attachmentPaths: edit.attachmentPaths }),
		createdAtMs: Math.max(current.createdAtMs + 1, Date.now()),
		state: "pending",
	};
	if (!validIntent(reopened)) throw new Error("quick_dispatch_intent_invalid_input");
	saveIntents(
		intents.map((intent) => (intent.intentId === intentId ? reopened : intent)),
		storage,
	);
	return reopened;
});

export interface QuickDispatchIntentResolutionV1 {
	resolvedName: string;
	resolvedBaseSha: string | null;
	resolvedSetupCommand: string | null;
}

/** First-writer authority for every derived launch input. Concurrent resumes
 * receive the already-pinned resolution instead of overwriting it. */
export const pinQuickDispatchIntentResolution = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	resolution: QuickDispatchIntentResolutionV1,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
): QuickDispatchIntentResolutionV1 => {
	const intents = loadIntents(storage);
	const current = intents.find((intent) => intent.intentId === intentId);
	if (!current) throw new Error("quick_dispatch_intent_not_found");
	if (
		current.resolvedName !== undefined &&
		current.resolvedBaseSha !== undefined &&
		current.resolvedSetupCommand !== undefined
	) {
		return {
			resolvedName: current.resolvedName,
			resolvedBaseSha: current.resolvedBaseSha,
			resolvedSetupCommand: current.resolvedSetupCommand,
		};
	}
	const pinned: QuickDispatchIntentResolutionV1 = {
		resolvedName: current.resolvedName ?? resolution.resolvedName,
		resolvedBaseSha: current.resolvedBaseSha === undefined
			? resolution.resolvedBaseSha
			: current.resolvedBaseSha,
		resolvedSetupCommand:
			current.resolvedSetupCommand === undefined
				? resolution.resolvedSetupCommand
				: current.resolvedSetupCommand,
	};
	const updated: QuickDispatchIntentV1 = {
		...current,
		...pinned,
	};
	if (!validIntent(updated)) {
		throw new Error("quick_dispatch_intent_invalid_input");
	}
	saveIntents(
		intents.map((intent) => (intent.intentId === intentId ? updated : intent)),
		storage,
	);
	return pinned;
});

/** First-writer authority for who starts the agent: the first attempt's
 * answer, which every later one gets too. It is never taken back, not even for
 * a backend that could not be reached: an earlier attempt's Run may be there. */
export const claimQuickDispatchStart = inDurableTurn(STORAGE_KEY, (
	intentId: string,
	starter: QuickDispatchStarter,
	storage: QuickDispatchIntentStorage | undefined = browserStorage(),
): QuickDispatchStarter => {
	const intents = loadIntents(storage);
	const current = intents.find((intent) => intent.intentId === intentId);
	if (!current) throw new Error("quick_dispatch_intent_not_found");
	if (current.startedBy) return current.startedBy;
	saveIntents(
		intents.map((intent) =>
			intent.intentId === intentId ? { ...intent, startedBy: starter } : intent,
		),
		storage,
	);
	return starter;
});
