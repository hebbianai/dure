// What Settings → Backends runs for an SSH backend (#1751, #1932, #1949): Set
// up installs this app's release on an SSH Host that has no backend and pins
// a profile linked to that Host; Update installs this app's release on a
// backend that runs an older one; Pin again pins this computer's profile to
// the backend that replaced the one it pinned. The CLI does the work and owns
// its refusals; this keeps each backend's run in this window and says what a
// refusal means for the person.

import { create } from "zustand";
import {
	type BackendActionOutcome,
	type BackendSetupCheck,
	type BackendUpdateProgress,
	repinDureBackend,
	setupDureBackend,
	updateDureBackend,
} from "@/lib/ipc/dureBackendActions";
import {
	BACKEND_WATCH_INTERVAL_MS,
	recheckBackends,
	useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";

export type BackendAction = "setup" | "update" | "repin";

/** What a refused action tells the person; each action has a sentence for
 * every failure it names, and for `other`. */
export type BackendActionFailure =
	| "mac"
	| "system"
	| "room"
	| "lingering"
	| "busy"
	| "running"
	| "connection"
	| "release"
	| "newer"
	| "hostKey"
	| "certified"
	| "password"
	| "keyFile"
	| "cli"
	| "noBackend"
	| "otherBackend"
	| "other";

/** What an action runs on: the profile it acts on, or for Set up the profile
 * it pins and the Host it sets that backend up on. */
export interface BackendActionSubject {
	readonly profileId: string;
	readonly hostId?: string;
}

type RunAction<Subject extends BackendActionSubject> = (
	subject: Subject,
	onStage: (progress: BackendUpdateProgress) => void,
) => Promise<BackendActionOutcome>;

type HostSubject = Required<BackendActionSubject>;

type NamedFailure = Exclude<BackendActionFailure, "other">;

interface BackendActionSpec<Subject extends BackendActionSubject> {
	readonly run: RunAction<Subject>;
	/** The CLI's and the app's refusal codes this action names. */
	readonly failures: ReadonlyMap<string, NamedFailure>;
}

const failures = (named: Record<string, NamedFailure>) =>
	new Map<string, NamedFailure>(Object.entries(named));

/** What an install of this app's release can be refused for, wherever it
 * goes. */
const INSTALL_FAILURES: Record<string, NamedFailure> = {
	backend_install_host_is_mac: "mac",
	backend_install_host_unsupported: "system",
	backend_install_libc_unsupported: "system",
	backend_install_disk_insufficient: "room",
	backend_install_lingering_refused: "lingering",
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
};

const ACTIONS: {
	readonly setup: BackendActionSpec<HostSubject>;
	readonly update: BackendActionSpec<BackendActionSubject>;
	readonly repin: BackendActionSpec<BackendActionSubject>;
} = {
	setup: {
		run: ({ hostId, profileId }, onStage) =>
			setupDureBackend(hostId, profileId, onStage),
		// Set up pins the profile from the app's own record of the Host.
		failures: failures({
			...INSTALL_FAILURES,
			backend_profiles_add_host_key_unknown: "hostKey",
			backend_profiles_add_host_key_certified_only: "certified",
			backend_profiles_add_password_auth: "password",
			backend_profiles_add_key_unavailable: "keyFile",
			backend_update_cli_unavailable: "cli",
		}),
	},
	update: {
		run: ({ profileId }, onStage) => updateDureBackend(profileId, onStage),
		failures: failures(INSTALL_FAILURES),
	},
	repin: {
		run: ({ profileId }) => repinDureBackend(profileId),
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

/** Refusals that say what the host is, not what went wrong: the backend
 * doesn't run on its system, which no retry changes. */
const FACTS: ReadonlySet<BackendActionFailure> = new Set(["mac", "system"]);

/** Whether a refusal states a fact about the host rather than a failure. */
export function backendActionFailureIsFact(failure: BackendActionFailure): boolean {
	return FACTS.has(failure);
}

/** Refusals the same action can't get past: the host runs another backend,
 * which only adding the profile again settles, or one the backend doesn't
 * run on. */
const DEAD_ENDS: ReadonlySet<BackendActionFailure> = new Set([
	"otherBackend",
	...FACTS,
]);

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

/** What a status says of the backend, to tell when it changed; a Host with
 * no backend yet has no status. */
function backendStatusBasis(status: BackendStatus | undefined): string {
	if (!status) return "absent";
	return `${status.kind}:${"version" in status ? status.version : ""}`;
}

/** The run a row shows: one under way, or one that ended while the backend
 * still stands as it did when it started. Once the backends watch reads it
 * anew (set up, updated, re-pinned, changed elsewhere, gone), its status
 * speaks for it. `status` is undefined on the row of a Host with no
 * backend. */
export function shownBackendAction(
	status: BackendStatus | undefined,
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

/** The action a row offers, given the run it shows: the one under way; none
 * once one succeeded or met a refusal it can't get past; otherwise Set up for
 * a Host with no backend (`status` undefined), Update for a backend on an
 * older release, which installs this app's, and Pin again for one another
 * generation replaced. */
export function offeredBackendAction(
	status: BackendStatus | undefined,
	run?: BackendActionRun,
): BackendAction | null {
	if (run?.phase === "running") return run.action;
	if (run?.phase === "done") return null;
	if (run?.phase === "failed" && DEAD_ENDS.has(run.failure)) return null;
	if (!status) return "setup";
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
	/** Each backend's latest action from this window, by profile ID, and each
	 * Host's latest Set up, by `hostRunKey`. */
	readonly runs: Readonly<Record<string, BackendActionRun>>;
	/** The SSH Hosts, by ID, whose latest check found that agents there stop
	 * at logout (`BackendSetupCheck.stopsAtLogout`). A Set up that finished
	 * there was let keep them running. */
	readonly stopsAtLogout: Readonly<Record<string, true>>;
}

export const useBackendActionStore = create<BackendActionState>(() => ({
	runs: {},
	stopsAtLogout: {},
}));

/** Keeps whether agents on SSH Host `hostId` stop at logout. */
function noteStopsAtLogout(hostId: string, stops: boolean) {
	useBackendActionStore.setState(({ stopsAtLogout }) => {
		if ((stopsAtLogout[hostId] === true) === stops) return {};
		const { [hostId]: _dropped, ...rest } = stopsAtLogout;
		return { stopsAtLogout: stops ? { ...rest, [hostId]: true } : rest };
	});
}

function setRun(profileId: string, run: BackendActionRun) {
	useBackendActionStore.setState(({ runs }) => ({
		runs: { ...runs, [profileId]: run },
	}));
}

/** Forgets each ended run once its backend stands otherwise than when the
 * run started: its status speaks from then on, and a backend that comes back
 * to that status later (replaced once more) offers its action anew. A
 * Host's Set up has no backend to stand otherwise: it stays until the next
 * Set up or check of that Host, or, once it succeeded, one watch pass. */
function forgetRunsOvertaken(backends: readonly BackendStatus[]) {
	useBackendActionStore.setState(({ runs }) => {
		const kept = Object.entries(runs).filter(([profileId, run]) => {
			if (run.phase === "running") return true;
			const status = backends.find(
				(backend) => backend.profileId === profileId,
			);
			return backendStatusBasis(status) === run.basis;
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

/** Where a Set up of SSH Host `hostId` keeps its run: by the Host, so the
 * run stays with its Host whatever profile ID that Host's row offers next. */
export function hostRunKey(hostId: string): string {
	return `host:${hostId}`;
}

/** Keeps on a Host's row what a check of it found: whether agents there stop
 * at logout, and that it can't take this app's release, as a Set up refused
 * there, or, once a check finds it can, no such refusal any more. A Set up
 * under way stays as it is. */
export function noteBackendSetupChecked(
	hostId: string,
	{
		refusal,
		stopsAtLogout,
	}: Pick<
		Extract<BackendSetupCheck, { kind: "checked" }>,
		"refusal" | "stopsAtLogout"
	>,
): void {
	noteStopsAtLogout(hostId, stopsAtLogout);
	const key = hostRunKey(hostId);
	const run = useBackendActionStore.getState().runs[key];
	if (run?.phase === "running") return;
	if (refusal === null) {
		if (run?.phase === "failed") dropRun(key, run);
		return;
	}
	setRun(
		key,
		settled("setup", backendStatusBasis(undefined), {
			kind: "refused",
			...refusal,
		}),
	);
}

interface BackendSetupRequest {
	/** The SSH Host whose Set up confirmation Settings → Backends opens next,
	 * as Add Host asks for it. */
	readonly hostId: string | null;
}

export const useBackendSetupRequestStore = create<BackendSetupRequest>(() => ({
	hostId: null,
}));

/** Asks Settings → Backends to open the Set up confirmation for `hostId`. */
export function askBackendSetup(hostId: string): void {
	useBackendSetupRequestStore.setState({ hostId });
}

/** Runs `action` for the backend `status` describes, unless this window is
 * already running one for it. Once it is done the backends are checked
 * again, so its status follows. */
export function startBackendAction(
	status: BackendStatus,
	action: Exclude<BackendAction, "setup">,
	run: RunAction<BackendActionSubject> = ACTIONS[action].run,
	recheck = recheckBackends,
): Promise<void> {
	return runAction(
		action,
		{ profileId: status.profileId },
		backendStatusBasis(status),
		run,
		recheck,
	);
}

/** Sets up this app's release on SSH Host `hostId`, which has no backend, as
 * profile `profileId`, unless this window is already setting one up there.
 * Once it is done the backends are checked again, so the Host's row turns
 * into its backend's. */
export function startBackendSetup(
	hostId: string,
	profileId: string,
	run: RunAction<HostSubject> = ACTIONS.setup.run,
	recheck = recheckBackends,
): Promise<void> {
	return runAction(
		"setup",
		{ hostId, profileId },
		backendStatusBasis(undefined),
		run,
		recheck,
	);
}

async function runAction<Subject extends BackendActionSubject>(
	action: BackendAction,
	subject: Subject,
	basis: string,
	run: RunAction<Subject>,
	recheck: () => void,
): Promise<void> {
	const key =
		subject.hostId === undefined ? subject.profileId : hostRunKey(subject.hostId);
	if (useBackendActionStore.getState().runs[key]?.phase === "running") return;
	// A stage can arrive after the answer; the run has ended by then.
	let ended = false;
	setRun(key, { action, basis, phase: "running", progress: null });
	const outcome = await run(subject, (progress) => {
		if (!ended) setRun(key, { action, basis, phase: "running", progress });
	});
	ended = true;
	const finished = settled(action, basis, outcome);
	setRun(key, finished);
	// The install let the user linger before it started the backend.
	if (subject.hostId !== undefined && finished.phase === "done")
		noteStopsAtLogout(subject.hostId, false);
	if (
		finished.phase === "done" ||
		(finished.phase === "failed" && backendActionWaits(finished.failure))
	)
		setTimeout(() => dropRun(key, finished), MARKING_TIME_MS);
	if (outcome.kind === "done") recheck();
}
