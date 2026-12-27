// The older backend that keeps this app's own from taking over (#1995). The
// native app keeps it for every window: it looks after each activation that
// failed, and runs the end a person asked for, so a window only shows it.

import { invoke } from "@tauri-apps/api/core";
import { asRecord } from "@/lib/payloadGuards";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";

const CHANGED_EVENT = "dure://backend/previous";

const STATES = ["answers", "unreachable", "unverified", "hung"] as const;
const CHECKS = ["process", "owner", "executable", "start", "lock"] as const;
const ENDS = [
	"asking",
	"ending",
	"starting",
	"answered",
	"changed",
	"backendStarting",
	"stillRunning",
	"notStarted",
	"failed",
] as const;

const STARTS = ["starting", "up", "failed"] as const;

/** Whether this computer's backend can be asked (#4418): it starts, also while
 * a failed attempt is repeated; it is up; or its start took longer than the
 * app allows. Attempts go on after that, so `up` can follow `failed`. */
export type BackendStart = (typeof STARTS)[number];
export type PreviousBackendCheckName = (typeof CHECKS)[number];
/** Where the end a person asked for stands, or how it went. */
export type PreviousBackendEnd = (typeof ENDS)[number];

interface PreviousBackendCheck {
	readonly check: PreviousBackendCheckName;
	readonly ok: boolean;
	readonly recorded: string | null;
	readonly found: string | null;
}

export interface PreviousBackend {
	readonly state: (typeof STATES)[number];
	readonly release: string | null;
	readonly processId: number | null;
	readonly startedAtMs: number | null;
	readonly executable: string | null;
	readonly checks: readonly PreviousBackendCheck[];
	/** Names exactly this process for an end; null unless every check held. */
	readonly process: string | null;
	/** A terminal ends it now. */
	readonly beingEnded: boolean;
}

export interface ShownPreviousBackend {
	/** This app's own release, the one that can't take over. */
	readonly appVersion: string;
	/** Null while nothing is in the way. */
	readonly backend: PreviousBackend | null;
	readonly end: PreviousBackendEnd | null;
	/** Whether the end is under way still, so nothing else is offered. */
	readonly underWay: boolean;
	/** This app's own backend is being started in place of an older one that
	 * serves, as a person asked. */
	readonly startingCurrent: boolean;
	/** This computer's backend is still starting while its store schema upgrades. */
	readonly updatingData: boolean;
	/** Null where the native app doesn't say: nothing is made of it then. */
	readonly start: BackendStart | null;
}

const text = (value: unknown) =>
	typeof value === "string" && value.length > 0 && value.length <= 4_096
		? value
		: null;
const count = (value: unknown) =>
	Number.isSafeInteger(value) && Number(value) > 0 ? Number(value) : null;

function parseBackend(value: unknown): PreviousBackend | null {
	const backend = asRecord(value);
	const state = STATES.find((known) => known === backend?.state);
	if (!backend || !state) return null;
	return {
		state,
		release: text(backend.release),
		processId: count(backend.processId),
		startedAtMs: count(backend.startedAtMs),
		executable: text(backend.executable),
		checks: (Array.isArray(backend.checks) ? backend.checks : []).flatMap(
			(entry: unknown) => {
				const found = asRecord(entry);
				const check = CHECKS.find((known) => known === found?.check);
				return found && check
					? [
							{
								check,
								ok: found.ok === true,
								recorded: text(found.recorded),
								found: text(found.found),
							},
						]
					: [];
			},
		),
		process: text(backend.process),
		beingEnded: backend.beingEnded === true,
	};
}

/** What the native app shows, or undefined where it can't be read. */
export function parseShownPreviousBackend(
	payload: unknown,
): ShownPreviousBackend | undefined {
	const shown = asRecord(payload);
	if (!shown || typeof shown.appVersion !== "string") return undefined;
	return {
		appVersion: shown.appVersion,
		backend: parseBackend(shown.backend),
		end: ENDS.find((known) => known === shown.end) ?? null,
		underWay: shown.underWay === true,
		startingCurrent: shown.startingCurrent === true,
		updatingData: shown.updatingData === true,
		start: STARTS.find((known) => known === shown.start) ?? null,
	};
}

/** Calls `onShown` with what is shown now and after each change. Full app
 * windows only; another is refused and hears nothing. */
export function followPreviousBackend(
	onShown: (shown: ShownPreviousBackend) => void,
): () => void {
	let changed = false;
	const stop = disposableListener(
		listenWhenReady<unknown>(CHANGED_EVENT, ({ payload }) => {
			const shown = parseShownPreviousBackend(payload);
			if (!shown) return;
			changed = true;
			onShown(shown);
		}).then((unlisten) => {
			// Read once it listens, so no change falls between. A change heard
			// meanwhile is newer than the answer.
			void invoke<unknown>("dure_previous_backend").then(
				(payload) => {
					const shown = parseShownPreviousBackend(payload);
					if (shown && !changed) onShown(shown);
				},
				() => {},
			);
			return unlisten;
		}),
	);
	return stop;
}

/** Looks at the older backend again; what it finds comes as a change. */
export function checkPreviousBackend(): Promise<void> {
	return invoke("dure_previous_backend_check");
}

/** Ends the process a person was shown, `process`, and no other. It goes on
 * whatever happens to this window; each stage comes as a change. */
export function endPreviousBackend(process: string): Promise<void> {
	return invoke("dure_previous_backend_end", { process });
}

/** Starts this app's own backend in place of the older one this computer runs
 * now. Rejects with why when it could not take over. Full app windows only. */
export function startCurrentBackend(): Promise<void> {
	return invoke("dure_backend_start_current");
}
