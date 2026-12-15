// What Settings → Backends runs for an SSH backend (#1751, #1932): Update
// installs this app's release on a backend that runs an older one; Pin again
// pins this computer's profile to the backend that replaced the one it
// pinned. The CLI does the work and owns its refusals; this keeps each
// backend's run in this window and says what a refusal means for the person.

import { create } from "zustand";
import {
	type BackendActionOutcome,
	type BackendUpdateProgress,
	repinDureBackend,
	updateDureBackend,
} from "@/lib/ipc/dureBackendActions";
import {
	BACKEND_WATCH_INTERVAL_MS,
	recheckBackends,
	useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";

export type BackendAction = "update" | "repin";

/** What a refused action tells the person; each action has a sentence for
 * every failure it names, and for `other`. */
export type BackendActionFailure =
	| "mac"
	| "system"
	| "room"
	| "busy"
	| "running"
	| "connection"
	| "release"
	| "newer"
	| "noBackend"
	| "otherBackend"
	| "other";

type RunAction = (
	profileId: string,
	onStage: (progress: BackendUpdateProgress) => void,
) => Promise<BackendActionOutcome>;

type NamedFailure = Exclude<BackendActionFailure, "other">;

interface BackendActionSpec {
	readonly run: RunAction;
	/** The CLI's and the app's refusal codes this action names. */
	readonly failures: ReadonlyMap<string, NamedFailure>;
}

const failures = (named: Record<string, NamedFailure>) =>
	new Map<string, NamedFailure>(Object.entries(named));

const ACTIONS: Readonly<Record<BackendAction, BackendActionSpec>> = {
	update: {
		run: updateDureBackend,
		failures: failures({
			backend_install_host_is_mac: "mac",
			backend_install_host_unsupported: "system",
			backend_install_libc_unsupported: "system",
			backend_install_disk_insufficient: "room",
			backend_install_host_busy: "busy",
			backend_update_running: "running",
			backend_install_ssh_failed: "connection",
			backend_profiles_add_ssh_failed: "connection",
			release_unavailable: "release",
			release_lookup_failed: "release",
			release_download_failed: "release",
			release_asset_missing: "release",
			release_asset_mismatch: "release",
			release_signature_invalid: "release",
			backend_install_downgrade_refused: "newer",
		}),
	},
	repin: {
		run: (profileId) => repinDureBackend(profileId),
		failures: failures({
			backend_update_running: "running",
			backend_profiles_add_ssh_failed: "connection",
			backend_profiles_add_no_backend: "noBackend",
			backend_profiles_repin_other_backend: "otherBackend",
		}),
	},
};

export function backendActionFailure(
	action: BackendAction,
	code: string,
): BackendActionFailure {
	return ACTIONS[action].failures.get(code) ?? "other";
}

/** Whether a refusal only says another update of the host is under way:
 * information to wait on, not an error. */
export function backendActionWaits(failure: BackendActionFailure): boolean {
	return failure === "busy" || failure === "running";
}

/** Refusals the same action can't get past: the host runs another backend,
 * which only adding the profile again settles. */
const DEAD_ENDS: ReadonlySet<BackendActionFailure> = new Set(["otherBackend"]);

/** How long an ended run that only marks time stays: a refusal that says
 * another update is under way, or a success the watch has not read back yet.
 * One pass of the backends watch: by then the other update may have ended,
 * however it ended, and the backend has been read anew, so the row shows its
 * status and action again. Only the main window sees a pass that changed
 * nothing, so every window counts the time itself. */
const MARKING_TIME_MS = BACKEND_WATCH_INTERVAL_MS;

export type BackendActionRun = {
	readonly action: BackendAction;
	/** The status the action started from (`backendStatusBasis`). */
	readonly basis: string;
} & (
	| {
			readonly phase: "running";
			/** The update stage under way; null until the first one starts,
			 * and for a re-pin, which has none. */
			readonly progress: BackendUpdateProgress | null;
	  }
	| {
			readonly phase: "done";
			/** The release an update installed; null after a re-pin. */
			readonly version: string | null;
	  }
	| {
			readonly phase: "failed";
			readonly failure: BackendActionFailure;
			/** The CLI's own sentence, shown under Details. */
			readonly detail: string;
	  }
);

/** What a status says of the backend, to tell when it changed. */
function backendStatusBasis(status: BackendStatus): string {
	return `${status.kind}:${"version" in status ? status.version : ""}`;
}

/** The run a row shows: one under way, or one that ended while the backend
 * still stands as it did when it started. Once the backends watch reads it
 * anew (updated, re-pinned, changed elsewhere, gone), its status speaks for
 * it. */
export function shownBackendAction(
	status: BackendStatus,
	run: BackendActionRun | undefined,
): BackendActionRun | undefined {
	if (run?.phase === "running") return run;
	return run?.basis === backendStatusBasis(status) ? run : undefined;
}

/** The status a row shows: a backend an action just updated or pinned again
 * is being checked while the row still shows that run, that is until the
 * watch reads the backend anew or one watch pass has gone by. */
export function shownBackendStatusKind(
	status: BackendStatus,
	run: BackendActionRun | undefined,
): BackendStatus["kind"] {
	return run?.phase === "done" ? "checking" : status.kind;
}

/** The action a backend's row offers, given the run it shows: the one under
 * way; none once one succeeded or met a refusal it can't get past; otherwise
 * Update for a backend on an older release, which installs this app's, and
 * Pin again for one another generation replaced. */
export function offeredBackendAction(
	status: BackendStatus,
	run?: BackendActionRun,
): BackendAction | null {
	if (run?.phase === "running") return run.action;
	if (run?.phase === "done") return null;
	if (run?.phase === "failed" && DEAD_ENDS.has(run.failure)) return null;
	switch (status.kind) {
		case "behind":
		case "outdated":
			return "update";
		case "replaced":
			return "repin";
		default:
			return null;
	}
}

interface BackendActionState {
	/** Each backend's latest action from this window, by profile ID. */
	readonly runs: Readonly<Record<string, BackendActionRun>>;
}

export const useBackendActionStore = create<BackendActionState>(() => ({
	runs: {},
}));

function setRun(profileId: string, run: BackendActionRun) {
	useBackendActionStore.setState(({ runs }) => ({
		runs: { ...runs, [profileId]: run },
	}));
}

/** Forgets each ended run once its backend stands otherwise than when the
 * run started: its status speaks from then on, and a backend that comes back
 * to that status later (replaced once more) offers its action anew. */
function forgetRunsOvertaken(backends: readonly BackendStatus[]) {
	useBackendActionStore.setState(({ runs }) => {
		const kept = Object.entries(runs).filter(([profileId, run]) => {
			if (run.phase === "running") return true;
			const status = backends.find(
				(backend) => backend.profileId === profileId,
			);
			return status !== undefined && backendStatusBasis(status) === run.basis;
		});
		return kept.length === Object.keys(runs).length
			? {}
			: { runs: Object.fromEntries(kept) };
	});
}

useBackendCompatibilityStore.subscribe((state, previous) => {
	if (state.backends !== previous.backends) forgetRunsOvertaken(state.backends);
});

/** Forgets `run`, unless another has taken its place since. */
function dropRun(profileId: string, run: BackendActionRun) {
	useBackendActionStore.setState(({ runs }) => {
		if (runs[profileId] !== run) return {};
		const { [profileId]: _dropped, ...rest } = runs;
		return { runs: rest };
	});
}

function settled(
	action: BackendAction,
	basis: string,
	outcome: BackendActionOutcome,
): BackendActionRun {
	return outcome.kind === "done"
		? { action, basis, phase: "done", version: outcome.version }
		: {
				action,
				basis,
				phase: "failed",
				failure: backendActionFailure(action, outcome.code),
				detail: outcome.message,
			};
}

/** Runs `action` for the backend `status` describes, unless this window is
 * already running one for it. Once it is done the backends are checked
 * again, so its status follows. */
export async function startBackendAction(
	status: BackendStatus,
	action: BackendAction,
	run: RunAction = ACTIONS[action].run,
	recheck = recheckBackends,
): Promise<void> {
	const { profileId } = status;
	if (useBackendActionStore.getState().runs[profileId]?.phase === "running")
		return;
	const basis = backendStatusBasis(status);
	// A stage can arrive after the answer; the run has ended by then.
	let ended = false;
	setRun(profileId, { action, basis, phase: "running", progress: null });
	const outcome = await run(profileId, (progress) => {
		if (!ended)
			setRun(profileId, { action, basis, phase: "running", progress });
	});
	ended = true;
	const finished = settled(action, basis, outcome);
	setRun(profileId, finished);
	if (
		finished.phase === "done" ||
		(finished.phase === "failed" && backendActionWaits(finished.failure))
	)
		setTimeout(() => dropRun(profileId, finished), MARKING_TIME_MS);
	if (outcome.kind === "done") recheck();
}
