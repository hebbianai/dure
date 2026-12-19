// Removing the backend on an SSH Host (#2245), read for the person: why it
// can't be removed now, what is freed, and where a removal from this window
// stands, or how it ended. The CLI owns the plan and its refusals.
import { create } from "zustand";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import {
	type BackendRemovalOutcome,
	type BackendRemovalPlan,
	type BackendRemovalPlanRead,
	type BackendRemovalStage,
	type RemovalLoss,
	readDureBackendRemovalPlan,
	removeDureBackend,
} from "@/lib/ipc/dureBackendRemoval";
import {
	recheckBackends,
	useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";

/** Why a backend can't be removed as things stand. */
export type BackendRemovalRefusal =
	| "agents"
	| "team"
	| "app"
	| "update"
	| "pinned"
	| "system"
	| "silent"
	| "hung"
	| "broken"
	| "linked"
	| "gone"
	| "notInstalled"
	| "unknown";

const REFUSALS: Readonly<Record<string, BackendRemovalRefusal>> = {
	backend_remove_team_hosted: "team",
	backend_remove_app_installed: "app",
	backend_remove_update_first: "update",
	backend_remove_other_backend: "pinned",
	backend_remove_host_unsupported: "system",
	backend_remove_backend_silent: "silent",
	backend_remove_hung: "hung",
	backend_remove_release_broken: "broken",
	backend_remove_folder_linked: "linked",
	backend_remove_nothing_there: "gone",
	backend_remove_not_installed: "notInstalled",
};

export function backendRemovalRefusal({
	refusal,
	stops,
}: BackendRemovalPlan): BackendRemovalRefusal | null {
	if (refusal === null) return null;
	// Without their list nobody can say which to stop.
	if (refusal.code === "backend_remove_agents_running")
		return stops.agents?.length ? "agents" : "unknown";
	return REFUSALS[refusal.code] ?? "unknown";
}

/** The refusals that updating the backend gets past: it puts a release there
 * that can do this, or starts a backend that stopped. */
const UPDATE_HELPS: ReadonlySet<BackendRemovalRefusal> = new Set([
	"update",
	"silent",
	"broken",
]);

export const updateGetsPast = (refusal: BackendRemovalRefusal): boolean =>
	UPDATE_HELPS.has(refusal);

/** The bytes a removal frees, or null when the server couldn't size a part. */
export function removalFreesBytes({
	removes,
}: BackendRemovalPlan): number | null {
	const sizes = [
		...[...removes.releases, ...removes.leftovers].map(({ bytes }) => bytes),
		...(removes.chatRuntime ? [removes.chatRuntime.bytes] : []),
	];
	return sizes.reduce<number | null>(
		(sum, bytes) => (sum === null || bytes === null ? null : sum + bytes),
		0,
	);
}

/** A folder there as a person writes it, with `~` for the home that holds
 * `keptPath`, the folder that stays. */
export function folderInHome(
	folder: string,
	keptPath: string | undefined,
): string {
	const home = keptPath?.replace(/\/[^/]+$/, "");
	if (!home) return folder;
	return folder === home
		? "~"
		: folder.startsWith(`${home}/`)
			? `~${folder.slice(home.length)}`
			: folder;
}

/** Why a removal changed nothing: the server isn't as its plan said any more,
 * something is being installed there, an older backend is still in the way, or
 * what the CLI says. */
type RemovalNotBegun = "changed" | "busy" | "older" | "other";

const NOT_BEGUN: Readonly<Record<string, RemovalNotBegun>> = {
	backend_remove_plan_changed: "changed",
	backend_remove_token_expired: "changed",
	backend_remove_token_spent: "changed",
	backend_remove_changed: "changed",
	backend_remove_agents_running: "changed",
	backend_remove_host_busy: "busy",
	backend_remove_install_locked: "busy",
	backend_remove_starting: "busy",
	backend_update_running: "busy",
	backend_remove_older_in_way: "older",
};

/** Where the removal of a backend stands, from this window. */
export type BackendRemovalRun =
	| { readonly phase: "running"; readonly stage: BackendRemovalStage | null }
	| ({
			readonly phase: "done";
			/** The registered Host it was the backend of, whose row says it once its
			 * own is gone. */
			readonly hostId: string | undefined;
	  } & Omit<Extract<BackendRemovalOutcome, { kind: "done" }>, "kind">)
	/** Nothing was removed and nothing changed. */
	| {
			readonly phase: "refused";
			readonly why: RemovalNotBegun;
			readonly detail: string;
	  }
	/** It stopped after it had begun `stage`, and what went before it stays
	 * done; with none, nobody can say how far it got. */
	| {
			readonly phase: "stopped";
			readonly stage: BackendRemovalStage | null;
			readonly lost: readonly RemovalLoss[];
			readonly detail: string;
	  };

/** A removal that may have begun: it stopped, or the CLI itself ended without
 * an answer, so that nobody can say whether it changed anything. */
const MAY_HAVE_BEGUN: ReadonlySet<string> = new Set([
	"backend_remove_stopped",
	"backend_update_failed",
	"backend_update_process_failed",
	"backend_update_output_limit",
	"",
]);

/** How a removal that didn't go through ended, having told of `heard` last. */
function endedRun(
	{
		code,
		reason,
		message,
		step,
		lost,
	}: Extract<BackendRemovalOutcome, { kind: "failed" }>,
	heard: BackendRemovalStage | null,
): BackendRemovalRun {
	if (MAY_HAVE_BEGUN.has(code))
		return { phase: "stopped", stage: step ?? heard, lost, detail: message };
	return {
		phase: "refused",
		why:
			NOT_BEGUN[reason ?? ""] ??
			NOT_BEGUN[code] ??
			// Its plan had no refusal when the person looked.
			(code in REFUSALS ? "changed" : "other"),
		detail: message,
	};
}

interface BackendRemovalState {
	/** Each backend's latest removal, by profile ID. */
	readonly runs: Readonly<Record<string, BackendRemovalRun>>;
	/** What the CLI said when this computer couldn't forget a profile, by its
	 * ID, until the next try. */
	readonly notForgotten: Readonly<Record<string, string>>;
}

export const useBackendRemovalStore = create<BackendRemovalState>(() => ({
	runs: {},
	notForgotten: {},
}));

function setRun(key: string, run: BackendRemovalRun | null) {
	useBackendRemovalStore.setState(({ runs }) => {
		const { [key]: _dropped, ...rest } = runs;
		return { runs: run ? { ...rest, [key]: run } : rest };
	});
}

// A profile that is there anew is another backend's: one set up since.
useBackendCompatibilityStore.subscribe(({ backends }, previous) => {
	if (backends === previous.backends) return;
	for (const { profileId } of backends) {
		if (
			useBackendRemovalStore.getState().runs[profileId]?.phase === "done" &&
			!previous.backends.some((backend) => backend.profileId === profileId)
		)
			setRun(profileId, null);
	}
});

/** Forgets what the row of profile `profileId` says of a removal that changed
 * nothing. */
export function forgetRefusedRemoval(profileId: string): void {
	if (useBackendRemovalStore.getState().runs[profileId]?.phase === "refused")
		setRun(profileId, null);
}

/** What Settings → Backends needs to remove a backend. */
export interface BackendRemoval {
	readonly readPlan: (profileId: string) => Promise<BackendRemovalPlanRead>;
	/** Carries out the plan that `token` stands for, on the backend of profile
	 * `profileId`, which serves the registered Host `hostId`, if any. */
	readonly remove: (
		subject: {
			readonly profileId: string;
			readonly hostId: string | undefined;
		},
		token: string,
	) => void;
	/** Takes the backend's profile, its pinned key, its link and its consents
	 * off this computer; nothing on the server changes. */
	readonly forget: (profileId: string) => void;
}

async function remove(
	{ profileId, hostId }: Parameters<BackendRemoval["remove"]>[0],
	token: string,
): Promise<void> {
	const { runs } = useBackendRemovalStore.getState();
	if (runs[profileId]?.phase === "running") return;
	// A step can arrive after the answer; the removal has ended by then.
	let ended = false;
	let heard: BackendRemovalStage | null = null;
	setRun(profileId, { phase: "running", stage: null });
	const outcome = await removeDureBackend(profileId, token, (stage) => {
		if (ended) return;
		heard = stage;
		setRun(profileId, { phase: "running", stage });
	});
	ended = true;
	if (outcome.kind === "failed") {
		setRun(profileId, endedRun(outcome, heard));
	} else {
		const { kind: _done, ...kept } = outcome;
		setRun(profileId, { phase: "done", hostId, ...kept });
	}
	recheckBackends();
}

function noteNotForgotten(profileId: string, why: string | null) {
	useBackendRemovalStore.setState(({ notForgotten }) => {
		const { [profileId]: _dropped, ...rest } = notForgotten;
		return {
			notForgotten: why === null ? rest : { ...rest, [profileId]: why },
		};
	});
}

async function forget(profileId: string): Promise<void> {
	noteNotForgotten(profileId, null);
	const outcome = await removeDureBackendProfile(profileId);
	if (
		outcome.kind === "refused" &&
		// Gone here already: that is what was asked for.
		outcome.code !== "backend_profiles_selection_not_found"
	) {
		noteNotForgotten(profileId, outcome.message || outcome.code);
		return;
	}
	const run = useBackendRemovalStore.getState().runs[profileId];
	// What its removal left on the server is still worth saying.
	setRun(
		profileId,
		run?.phase === "done"
			? {
					...run,
					profilesLeft: run.profilesLeft.filter((left) => left !== profileId),
				}
			: null,
	);
	recheckBackends();
}

export const backendRemoval: BackendRemoval = {
	readPlan: readDureBackendRemovalPlan,
	remove: (subject, token) => void remove(subject, token),
	forget: (profileId) => void forget(profileId),
};
