// Removing the backend on an SSH Host (#2245), read for the person: why it
// can't be removed now, what is freed, and where a removal from this window
// stands, or how it ended. The CLI owns the plan and its refusals. What a
// removal that stopped halfway has left stays known over a restart, until it is
// finished, the backend is set up or kept, or the person puts it away.
import { create } from "zustand";
import { persist } from "zustand/middleware";
import {
	scheduleDraft,
	scheduleErrorMessage,
} from "@/lib/automations/scheduleContract";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import {
	type BackendRemovalOutcome,
	type BackendRemovalPlan,
	type BackendRemovalStage,
	type BackendRemovalStays,
	type RemovalLoss,
	readDureBackendRemovalPlan,
	removeDureBackend,
} from "@/lib/ipc/dureBackendRemoval";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { useBackendActionStore } from "@/lib/platform/backendActions";
import {
	recheckBackends,
	useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { sameSshAddress, type SshAddress } from "@/lib/ssh/sshAddress";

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
	continues,
	stops,
}: BackendRemovalPlan): BackendRemovalRefusal | null {
	if (refusal === null)
		// A list nobody could read is never shown as an empty one.
		return !continues && Object.values(stops).includes(null) ? "unknown" : null;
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
 * the plan was too old or used already, something is being installed there, an
 * older backend is still in the way, or what the CLI says. */
type RemovalNotBegun = "changed" | "old" | "busy" | "older" | "other";

const NOT_BEGUN: Readonly<Record<string, RemovalNotBegun>> = {
	backend_remove_plan_changed: "changed",
	backend_remove_changed: "changed",
	backend_remove_agents_running: "changed",
	backend_remove_token_expired: "old",
	backend_remove_token_spent: "old",
	backend_remove_host_busy: "busy",
	backend_remove_install_locked: "busy",
	backend_remove_starting: "busy",
	backend_update_running: "busy",
	backend_remove_older_in_way: "older",
};

/** What the person was shown and confirmed, for when the server's own answer
 * never comes. */
interface ConfirmedRemoval {
	readonly remote?: SshAddress;
	readonly hostId: string | undefined;
	readonly keptPath: string | null;
	readonly phones: readonly string[];
	readonly stays: BackendRemovalStays;
}

/** Where the removal of a backend stands. */
export type BackendRemovalRun =
	| {
			readonly phase: "running";
			readonly remote?: SshAddress;
			readonly stage: BackendRemovalStage | null;
			/** What an earlier try that stopped had taken from it already. */
			readonly lost: readonly RemovalLoss[];
	  }
	| ({
			readonly phase: "done";
			readonly remote?: SshAddress;
			/** The registered Host it was the backend of, whose row says it once its
			 * own is gone. */
			readonly hostId: string | undefined;
			/** The phones that may not have heard, when the server's answer never
			 * came. */
			readonly maybeUntoldPhones: readonly string[];
	  } & Omit<Extract<BackendRemovalOutcome, { kind: "done" }>, "kind">)
	/** It stopped after it had begun `stage`, and what went before it stays
	 * done; with none, nobody can say how far it got. */
	| {
			readonly phase: "stopped";
			readonly remote?: SshAddress;
			readonly stage: BackendRemovalStage | null;
			/** The server never said why, so it may have gone on by itself: a backend
			 * that turns out to be gone since then says that it finished. Never when
			 * it was gone before this try, as that would prove nothing. */
			readonly goesOn: boolean;
			readonly lost: readonly RemovalLoss[];
			readonly detail: string;
			readonly confirmed: ConfirmedRemoval;
	  }
	/** It stopped, and the backend goes on: what it still lacks. */
	| {
			readonly phase: "kept";
			readonly remote?: SshAddress;
			readonly lost: readonly RemovalLoss[];
	  };

/** The profile ID can be reused while the old server is being removed. */
export function shownBackendRemoval(
	backend: BackendStatus | undefined,
	run: BackendRemovalRun | undefined,
): BackendRemovalRun | undefined {
	const remote = backend?.remote;
	if (run?.remote && remote && !sameSshAddress(run.remote, remote)) return undefined;
	return run;
}

/** A try that removed nothing and changed nothing. */
interface RemovalNotBegunNote {
	readonly why: RemovalNotBegun;
	readonly detail: string;
}

/** A removal that may have begun: it stopped, or the CLI itself ended without
 * an answer, so that nobody can say whether it changed anything. */
const MAY_HAVE_BEGUN: ReadonlySet<string> = new Set([
	"backend_remove_stopped",
	"backend_update_failed",
	"backend_update_process_failed",
	"backend_update_output_limit",
	"",
]);

const notBegunWhy = (code: string, reason: string | null): RemovalNotBegun =>
	NOT_BEGUN[reason ?? ""] ??
	NOT_BEGUN[code] ??
	// Its plan had no refusal when the person looked.
	(code in REFUSALS ? "changed" : "other");

/** What both tries took: the later one no longer finds what the first took. */
const bothLost = (
	first: readonly RemovalLoss[],
	then: readonly RemovalLoss[],
): readonly RemovalLoss[] => [
	...first.filter(({ what }) => !then.some((loss) => loss.what === what)),
	...then,
];

interface BackendRemovalState {
	/** Each backend's latest removal, by profile ID. */
	readonly runs: Readonly<Record<string, BackendRemovalRun>>;
	/** The latest try for a profile that changed nothing, until the next one. */
	readonly notBegun: Readonly<Record<string, RemovalNotBegunNote>>;
	/** What the CLI said when this computer couldn't forget a profile, by its
	 * ID, until the next try. */
	readonly notForgotten: Readonly<Record<string, string>>;
	/** Why schedules that a removal paused couldn't be turned on again when it
	 * was given up, by profile ID, until the next try. */
	readonly stillPaused: Readonly<Record<string, string>>;
}

type HalfwayRun = Extract<BackendRemovalRun, { phase: "stopped" | "kept" }>;

const isHalfway = (run: unknown): run is HalfwayRun => {
	const { phase, lost } = (run ?? {}) as Partial<HalfwayRun>;
	return (phase === "stopped" || phase === "kept") && Array.isArray(lost);
};

const halfwayOf = (runs: unknown) =>
	Object.fromEntries(
		Object.entries((runs ?? {}) as BackendRemovalState["runs"]).filter(
			(entry): entry is [string, HalfwayRun] => isHalfway(entry[1]),
		),
	);

export const useBackendRemovalStore = create<BackendRemovalState>()(
	persist(
		(): BackendRemovalState => ({
			runs: {},
			notBegun: {},
			notForgotten: {},
			stillPaused: {},
		}),
		{
			name: "dure-backend-removals",
			version: 1,
			storage: createReferenceAwareLocalStorage(),
			partialize: ({ runs }) => ({ runs: halfwayOf(runs) }),
			merge: (kept, current) => ({
				...current,
				runs: halfwayOf((kept as Partial<BackendRemovalState> | null)?.runs),
			}),
		},
	),
);

/** Puts `value` at `key`, or takes what is there away. */
function put<Field extends keyof BackendRemovalState>(
	field: Field,
	key: string,
	value: BackendRemovalState[Field][string] | null,
) {
	useBackendRemovalStore.setState((state) => {
		const { [key]: held, ...rest } = state[field];
		if (value === null && held === undefined) return {};
		return { [field]: value === null ? rest : { ...rest, [key]: value } };
	});
}

const runOf = (profileId: string) =>
	useBackendRemovalStore.getState().runs[profileId];

/** The backend of a removal that stopped goes on: only what it lost is still
 * to be said. */
function keep(profileId: string, run: HalfwayRun, lost = run.lost) {
	put(
		"runs",
		profileId,
		lost.length > 0 ? { phase: "kept", remote: run.remote, lost } : null,
	);
}

const withoutService = (lost: readonly RemovalLoss[]) =>
	lost.filter(({ what }) => what !== "service");

/** Whether a backend is there, whatever it lacks. */
const IS_THERE: ReadonlySet<BackendStatus["kind"]> = new Set([
	"current",
	"behind",
	"outdated",
	"waiting",
	"replaced",
]);

const backendOf = (
	profileId: string,
	backends = useBackendCompatibilityStore.getState().backends,
) => backends.find((backend) => backend.profileId === profileId);

/** Whether the server may still be deleting the last files by itself: nobody
 * has seen this removal stop. */
export const mayFinishByItself = (run: BackendRemovalRun): boolean =>
	run.phase === "stopped" && run.stage === "files" && run.goesOn;

/** The server finished by itself; its answer never came. */
function finishedByItself(
	profileId: string,
	{ confirmed }: Extract<BackendRemovalRun, { phase: "stopped" }>,
) {
	const { hostId, remote, keptPath, phones, stays } = confirmed;
	put("runs", profileId, {
		phase: "done",
		remote,
		hostId,
		keptPath,
		untoldPhones: [],
		maybeUntoldPhones: phones,
		stays,
		profilesLeft: [profileId],
	});
}

useBackendCompatibilityStore.subscribe(({ backends }, previous) => {
	if (backends === previous.backends) return;
	for (const backend of backends) {
		const { profileId, kind } = backend;
		const run = shownBackendRemoval(backend, runOf(profileId));
		if (!run || run.phase === "running") continue;
		const prior = backendOf(profileId, previous.backends);
		const was = shownBackendRemoval(prior, run) ? prior?.kind : undefined;
		if (IS_THERE.has(kind) && !(was && IS_THERE.has(was))) {
			// It was set up again, or started, or the way to it is back. Another
			// backend in its place never had what this one lost.
			if (run.phase === "done" || kind === "replaced")
				put("runs", profileId, null);
			else
				keep(profileId, run, was === "gone" ? withoutService(run.lost) : run.lost);
		} else if (kind === "gone" && run.phase === "stopped" && run.goesOn) {
			finishedByItself(profileId, run);
		}
	}
});

// An update is the person's way to keep the backend: its own words are the
// row's from then on, and it brings the start at boot back.
useBackendActionStore.subscribe(({ runs }, previous) => {
	for (const [profileId, action] of Object.entries(runs)) {
		const was = previous.runs[profileId];
		if (action === was) continue;
		const run = shownBackendRemoval(backendOf(profileId), runOf(profileId));
		if (action.phase === "running" && was?.phase !== "running") {
			put("notBegun", profileId, null);
			if (run?.phase === "stopped") keep(profileId, run);
		} else if (
			action.phase === "done" &&
			action.action === "update" &&
			run?.phase === "kept"
		) {
			keep(profileId, run, withoutService(run.lost));
		}
	}
});

/** Forgets what the row of profile `profileId` says of a try that changed
 * nothing: another one begins. */
export function forgetNotBegunRemoval(profileId: string): void {
	put("notBegun", profileId, null);
	put("stillPaused", profileId, null);
}

/** Puts away what the backend of profile `profileId` still lacks after a
 * removal that stopped: the person has read it. */
export function dismissKeptBackendNote(profileId: string): void {
	if (runOf(profileId)?.phase === "kept") put("runs", profileId, null);
}

/** What Settings → Backends needs to remove a backend. */
export interface BackendRemoval {
	readonly readPlan: typeof readDureBackendRemovalPlan;
	/** Carries `plan` out on the backend of profile `profileId`, which serves
	 * the registered Host `hostId`, if any. When that changes nothing, the
	 * schedules `paused` for it are turned on again. */
	readonly remove: (
		subject: {
			readonly profileId: string;
			readonly hostId: string | undefined;
		},
		plan: BackendRemovalPlan,
		paused?: readonly string[],
	) => void;
	/** Turns the schedules `ids`, which a removal paused, on again: the person
	 * gave it up. */
	readonly resumeSchedules: (
		profileId: string,
		ids: readonly string[],
	) => Promise<void>;
	/** Reads the server of a removal that may still finish by itself once more,
	 * so that its run says whether it finished or stopped. */
	readonly lookAgain: (profileId: string) => Promise<void>;
	/** Takes the backend's profile, its pinned key, its link and its consents
	 * off this computer; nothing on the server changes. */
	readonly forget: (profileId: string) => void;
}

async function resumeSchedules(
	profileId: string,
	ids: readonly string[],
): Promise<void> {
	if (ids.length === 0) return;
	put("stillPaused", profileId, null);
	let failure: string | null = null;
	try {
		const client = createScheduleClient({ profileId });
		const { authority, schedules, complete } = await client.list();
		const listed = new Map(schedules.map((each) => [each.scheduleId, each]));
		for (const id of ids) {
			const schedule = listed.get(id);
			if (!schedule) {
				// One that is gone needs nothing; a cut list can't say so.
				if (!complete) failure ??= id;
				continue;
			}
			if (schedule.enabled) continue;
			try {
				await client.put(
					{
						...scheduleDraft(schedule),
						enabled: true,
						schemaVersion: 1,
						scheduleId: id,
						expectedRevision: schedule.revision,
						idempotencyKey: `schedule-put-${crypto.randomUUID()}`,
					},
					authority,
				);
			} catch (error) {
				failure ??= `${schedule.name}: ${scheduleErrorMessage(error)}`;
			}
		}
	} catch (error) {
		failure = scheduleErrorMessage(error);
	}
	if (failure !== null) put("stillPaused", profileId, failure);
}

async function remove(
	{ profileId, hostId }: Parameters<BackendRemoval["remove"]>[0],
	plan: BackendRemovalPlan,
	paused: readonly string[] = [],
): Promise<void> {
	const before = runOf(profileId);
	if (plan.token === null || before?.phase === "running") return;
	const backend = backendOf(profileId);
	const matching = shownBackendRemoval(backend, before);
	const halfway = isHalfway(matching) ? matching : undefined;
	const lostBefore = halfway?.lost ?? [];
	const remote = backend?.remote ?? halfway?.remote;
	const confirmed: ConfirmedRemoval = {
		remote,
		hostId,
		keptPath: plan.keeps.data?.path ?? null,
		phones: plan.stops.phones ?? [],
		stays: {
			...plan.keeps.releases,
			misplaced: [],
			lingering: plan.keeps.lingering,
			settingsCopies: plan.keeps.settingsCopies,
		},
	};
	// A step can arrive after the answer; the removal has ended by then.
	let ended = false;
	let heard: BackendRemovalStage | null = null;
	const at = (stage: BackendRemovalStage | null) =>
		put("runs", profileId, { phase: "running", remote, stage, lost: lostBefore });
	put("notBegun", profileId, null);
	const wasGone = backend?.kind === "gone";
	at(null);
	const outcome = await removeDureBackend(profileId, plan.token, (stage) => {
		if (ended) return;
		heard = stage;
		at(stage);
	});
	ended = true;
	if (outcome.kind === "done") {
		const { kind: _done, ...kept } = outcome;
		put("runs", profileId, {
			phase: "done",
			remote,
			hostId,
			maybeUntoldPhones: [],
			...kept,
		});
	} else if (MAY_HAVE_BEGUN.has(outcome.code)) {
		const stage = outcome.step ?? heard;
		put("runs", profileId, {
			phase: "stopped",
			remote,
			stage,
			goesOn: outcome.reason === null && !wasGone,
			// From that step on there is no backend left to keep.
			lost: stage === "files" ? [] : bothLost(lostBefore, outcome.lost),
			detail: outcome.message,
			confirmed,
		});
	} else {
		// Nothing has changed, so what an earlier try left is still so.
		put("runs", profileId, halfway ?? null);
		put("notBegun", profileId, {
			why: notBegunWhy(outcome.code, outcome.reason),
			detail: outcome.message,
		});
		void resumeSchedules(profileId, paused);
	}
	recheckBackends();
}

/** A look reads the server this often, this many times. Together that is longer
 * than the ten seconds for which a server may wait for its programs to end
 * before it deletes anything more. */
const LOOK_MS = 3_000;
const LOOKS = 5;

async function lookAgain(profileId: string): Promise<void> {
	const run = runOf(profileId);
	if (run?.phase !== "stopped") return;
	let before: string | null = null;
	for (let look = 1; look <= LOOKS; look += 1) {
		const read = await readDureBackendRemovalPlan(profileId);
		// The person, or a check of the backends, was faster.
		if (runOf(profileId) !== run) return;
		// Nobody can say more than before.
		if (read.kind !== "plan") break;
		if (backendRemovalRefusal(read.plan) === "gone") {
			finishedByItself(profileId, run);
			break;
		}
		const left = JSON.stringify(read.plan.removes);
		// Some of it went meanwhile, so the server is still at it.
		if (before !== null && left !== before) break;
		if (look === LOOKS) {
			put("runs", profileId, { ...run, goesOn: false });
			break;
		}
		before = left;
		await new Promise((resolve) => setTimeout(resolve, LOOK_MS));
	}
	recheckBackends();
}

async function forget(profileId: string): Promise<void> {
	put("notForgotten", profileId, null);
	const outcome = await removeDureBackendProfile(profileId);
	if (
		outcome.kind === "refused" &&
		// Gone here already: that is what was asked for.
		outcome.code !== "backend_profiles_selection_not_found"
	) {
		put("notForgotten", profileId, outcome.message || outcome.code);
		return;
	}
	put("notBegun", profileId, null);
	const run = runOf(profileId);
	// What its removal left on the server is still worth saying.
	put(
		"runs",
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
	remove: (subject, plan, paused) => void remove(subject, plan, paused),
	resumeSchedules,
	lookAgain,
	forget: (profileId) => void forget(profileId),
};
