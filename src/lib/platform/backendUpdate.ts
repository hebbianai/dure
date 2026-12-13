// Updating an SSH backend from Settings → Backends (#1751). The CLI does the
// work and owns its refusals; this keeps each backend's run in this window and
// says what a refusal means for the person.

import { create } from "zustand";
import {
	type BackendUpdateOutcome,
	type BackendUpdateProgress,
	updateDureBackend,
} from "@/lib/ipc/dureBackendUpdate";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";

/** What a refused update tells the person; each has its sentence. */
export type BackendUpdateFailure =
	| "mac"
	| "system"
	| "room"
	| "busy"
	| "running"
	| "connection"
	| "release"
	| "newer"
	| "other";

const FAILURES: ReadonlyMap<string, BackendUpdateFailure> = new Map(
	Object.entries({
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
	} satisfies Record<string, BackendUpdateFailure>),
);

export function backendUpdateFailure(code: string): BackendUpdateFailure {
	return FAILURES.get(code) ?? "other";
}

/** Whether a refusal only says another update of the host is under way:
 * information to wait on, not an error. */
export function backendUpdateWaits(failure: BackendUpdateFailure): boolean {
	return failure === "busy" || failure === "running";
}

export type BackendUpdateRun = {
	/** The status the update started from (`backendStatusBasis`). */
	readonly basis: string;
} & (
	| {
			readonly phase: "running";
			/** The stage under way; null until the first one starts. */
			readonly progress: BackendUpdateProgress | null;
	  }
	| { readonly phase: "updated"; readonly version: string }
	| {
			readonly phase: "failed";
			readonly failure: BackendUpdateFailure;
			/** The CLI's own sentence, shown under Details. */
			readonly detail: string;
	  }
);

/** What a status says of the backend's release, to tell when it changed. */
export function backendStatusBasis(status: BackendStatus): string {
	return `${status.kind}:${"version" in status ? status.version : ""}`;
}

/** The run a row shows: one under way, or one that ended while the backend
 * still stands as it did when it started. Once the backends watch reads it
 * anew (updated, updated elsewhere, gone), its status speaks for it. */
export function shownBackendUpdate(
	status: BackendStatus,
	run: BackendUpdateRun | undefined,
): BackendUpdateRun | undefined {
	if (run?.phase === "running") return run;
	return run?.basis === backendStatusBasis(status) ? run : undefined;
}

/** Whether Update installs anything new: the backend runs an older release. */
export function offersBackendUpdate(status: BackendStatus): boolean {
	return status.kind === "behind" || status.kind === "outdated";
}

interface BackendUpdateState {
	/** Each backend updated from this window, by profile ID. */
	readonly runs: Readonly<Record<string, BackendUpdateRun>>;
}

export const useBackendUpdateStore = create<BackendUpdateState>(() => ({
	runs: {},
}));

function setRun(profileId: string, run: BackendUpdateRun) {
	useBackendUpdateStore.setState(({ runs }) => ({
		runs: { ...runs, [profileId]: run },
	}));
}

function settled(
	basis: string,
	outcome: BackendUpdateOutcome,
): BackendUpdateRun {
	return outcome.kind === "updated"
		? { basis, phase: "updated", version: outcome.version }
		: {
				basis,
				phase: "failed",
				failure: backendUpdateFailure(outcome.code),
				detail: outcome.message,
			};
}

/** Updates the backend `status` describes to this app's release, unless this
 * window is already updating it. Once it is updated the backends are checked
 * again, so its status follows. */
export async function startBackendUpdate(
	status: BackendStatus,
	update = updateDureBackend,
	recheck = recheckBackends,
): Promise<void> {
	const { profileId } = status;
	if (useBackendUpdateStore.getState().runs[profileId]?.phase === "running")
		return;
	const basis = backendStatusBasis(status);
	// A stage can arrive after the answer; the run has ended by then.
	let ended = false;
	setRun(profileId, { basis, phase: "running", progress: null });
	const outcome = await update(profileId, (progress) => {
		if (!ended) setRun(profileId, { basis, phase: "running", progress });
	});
	ended = true;
	setRun(profileId, settled(basis, outcome));
	if (outcome.kind === "updated") recheck();
}
