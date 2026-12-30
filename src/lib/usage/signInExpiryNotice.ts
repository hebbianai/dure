/**
 * Pure selection and seen-state logic for the proactive 3-day bundled sign-in
 * expiry notice (#4749).
 *
 * Rules:
 * - Triggers once at least one unseen signed-in login ends within 3 days.
 * - Bundles every unseen signed-in login ending within the next 7 days into
 *   one message, sorted soonest-first.
 * - Records every named `(loginKey, loginExpiresAtMs)` when acknowledged so
 *   the same sign-in is never announced twice, while a later re-sign-in (with
 *   a new expiry date) announces again when it reaches 3 days.
 */

import { accountChoiceLabel, registryLoginChoices } from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	clientStorage,
	isNativeClientStorageActive,
} from "@/lib/persistence/clientStorage";
import { SIGN_IN_EXPIRES_SOON_MS } from "@/lib/usage/signedOutDetail";
import type { AccountProfile, Provider } from "@/types";

const DAY_MS = 24 * 60 * 60 * 1000;

/** A login ending within this window triggers the bundled notice. */
export const SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS = 3 * DAY_MS;

/** Every unseen login ending within this window joins the bundled notice. */
export const SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS = SIGN_IN_EXPIRES_SOON_MS;

/** Persisted seen map in localStorage (`key -> loginExpiresAtMs`). */
export const SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY = "dure:sign-in-expiry-notice:seen:v1";

const MAX_SEEN_ENTRIES = 200;

export interface ExpiringSignInEntry {
	/** Stable identity across refreshes/renames (`profileId\0provider\0generationOrId`). */
	readonly key: string;
	readonly backendProfileId: string;
	/** Display name of a remote server, omitted for this computer. */
	readonly serverName?: string;
	readonly provider: Provider;
	readonly accountName: string;
	readonly loginExpiresAtMs: number;
}

export type SeenSignInExpiries = Readonly<Record<string, number>>;

export interface SignInExpiryNoticeBundle {
	/** Soonest-expiring login; determines which server/provider Settings opens to. */
	readonly primary: ExpiringSignInEntry;
	readonly entries: readonly ExpiringSignInEntry[];
}

export interface SignInExpirySource {
	readonly backendProfileId: string;
	readonly serverName?: string;
	readonly provider: Provider;
	readonly snapshot: BackendLoginRegistry;
	/** Local accounts (passed only for the local backend). */
	readonly localAccounts?: readonly AccountProfile[];
}

/** Whether a recorded expiry timestamp refers to the same sign-in as `expiresAtMs`. */
function isSameSignInExpiry(seenMs: number, expiresAtMs: number): boolean {
	return Math.abs(seenMs - expiresAtMs) < DAY_MS;
}

function generationForChoice(snapshot: BackendLoginRegistry, choiceId: string): string | undefined {
	return snapshot.profiles.find((profile) => profile.referenceId === choiceId)?.credentialGeneration;
}

/** Collects all signed-in logins with a valid future expiry within 7 days across
 * the given backend snapshots. */
export function collectExpiringSignIns(
	sources: readonly SignInExpirySource[],
	nowMs: number,
): ExpiringSignInEntry[] {
	const entries = new Map<string, ExpiringSignInEntry>();
	for (const source of sources) {
		const { choices } = registryLoginChoices(
			source.provider,
			source.snapshot,
			source.localAccounts ?? [],
		);
		for (const choice of choices) {
			const reading = choice.reading;
			if (!reading || reading.signedIn === false) continue;
			const expiresAtMs = reading.loginExpiresAtMs;
			if (
				typeof expiresAtMs !== "number" ||
				!Number.isFinite(expiresAtMs) ||
				expiresAtMs <= nowMs ||
				expiresAtMs - nowMs > SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS
			) {
				continue;
			}
			const generation = generationForChoice(source.snapshot, choice.id);
			const key = `${source.backendProfileId}\u0000${source.provider}\u0000${generation ?? choice.id}`;
			if (entries.has(key)) continue;
			entries.set(key, {
				key,
				backendProfileId: source.backendProfileId,
				...(source.serverName ? { serverName: source.serverName } : {}),
				provider: source.provider,
				accountName: accountChoiceLabel(choice),
				loginExpiresAtMs: expiresAtMs,
			});
		}
	}
	return sortExpiringSignIns([...entries.values()]);
}

function sortExpiringSignIns(entries: ExpiringSignInEntry[]): ExpiringSignInEntry[] {
	return entries.sort(
		(a, b) =>
			a.loginExpiresAtMs - b.loginExpiresAtMs ||
			(a.serverName ?? "").localeCompare(b.serverName ?? "") ||
			a.accountName.localeCompare(b.accountName),
	);
}

function isUnseen(entry: ExpiringSignInEntry, seen: SeenSignInExpiries): boolean {
	const recorded = seen[entry.key];
	return recorded === undefined || !isSameSignInExpiry(recorded, entry.loginExpiresAtMs);
}

/** Selects the bundled notice when at least one unseen login ends within 3 days,
 * naming every unseen login ending within the next 7 days together. */
export function selectSignInExpiryNotice(
	entries: readonly ExpiringSignInEntry[],
	seen: SeenSignInExpiries,
	nowMs: number,
): SignInExpiryNoticeBundle | null {
	const unseen = sortExpiringSignIns(
		entries.filter(
			(entry) =>
				entry.loginExpiresAtMs > nowMs &&
				entry.loginExpiresAtMs - nowMs <= SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS &&
				isUnseen(entry, seen),
		),
	);
	if (unseen.length === 0) return null;
	const hasTrigger = unseen.some(
		(entry) => entry.loginExpiresAtMs - nowMs <= SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS,
	);
	if (!hasTrigger) return null;
	return { primary: unseen[0], entries: unseen };
}

/** Earliest epoch ms when an unseen 4–7 day login crosses into the 3-day trigger
 * window, or null when nothing is waiting. */
export function nextSignInExpiryTriggerMs(
	entries: readonly ExpiringSignInEntry[],
	seen: SeenSignInExpiries,
	nowMs: number,
): number | null {
	let earliest: number | null = null;
	for (const entry of entries) {
		if (!isUnseen(entry, seen)) continue;
		const remaining = entry.loginExpiresAtMs - nowMs;
		if (remaining <= SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS || remaining > SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS) {
			continue;
		}
		const triggerAt = entry.loginExpiresAtMs - SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS;
		if (earliest === null || triggerAt < earliest) earliest = triggerAt;
	}
	return earliest;
}

/** Which computer Settings -> Accounts should open for `entries`: that
 * computer when every named login lives on one computer, else this computer
 * where the server selector reaches the others. */
export function signInExpiryTargetServer(entries: readonly ExpiringSignInEntry[]): string {
	const servers = new Set(entries.map((entry) => entry.backendProfileId));
	return servers.size === 1 ? entries[0].backendProfileId : LOCAL_BACKEND_PROFILE;
}

/** Records `entries` as already announced and prunes expired records. */
export function recordSeenSignInExpiries(
	seen: SeenSignInExpiries,
	entries: readonly ExpiringSignInEntry[],
	nowMs: number,
): SeenSignInExpiries {
	const cutoff = nowMs - DAY_MS;
	const merged: Array<[string, number]> = [];
	for (const [key, expiresAtMs] of Object.entries(seen)) {
		if (typeof expiresAtMs === "number" && Number.isFinite(expiresAtMs) && expiresAtMs > cutoff) {
			merged.push([key, expiresAtMs]);
		}
	}
	const next = new Map<string, number>(merged);
	for (const entry of entries) {
		next.set(entry.key, entry.loginExpiresAtMs);
	}
	const bounded = [...next.entries()]
		.sort((a, b) => b[1] - a[1])
		.slice(0, MAX_SEEN_ENTRIES);
	return Object.fromEntries(bounded);
}

export function readSeenSignInExpiries(
	storage: Pick<Storage, "getItem"> | null | undefined = defaultStorage(),
): SeenSignInExpiries {
	if (!storage) return {};
	try {
		const raw = storage.getItem(SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY);
		if (!raw) return {};
		const parsed: unknown = JSON.parse(raw);
		if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
		const out: Record<string, number> = {};
		for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
			if (typeof value === "number" && Number.isFinite(value) && value > 0) {
				out[key] = value;
			}
		}
		return out;
	} catch {
		return {};
	}
}

export function writeSeenSignInExpiries(
	seen: SeenSignInExpiries,
	storage: Pick<Storage, "setItem"> | null | undefined = defaultStorage(),
): void {
	if (!storage) return;
	try {
		storage.setItem(SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY, JSON.stringify(seen));
	} catch {
		// Ignore unavailable or quota-full storage; in-memory state still prevents repeats.
	}
}

function defaultStorage(): Storage | null {
	try {
		if (isNativeClientStorageActive()) return clientStorage;
		return typeof localStorage !== "undefined" ? clientStorage : null;
	} catch {
		return null;
	}
}
