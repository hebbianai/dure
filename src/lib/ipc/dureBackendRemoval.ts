// Removing a backend from its server (#2245), as the app's own channel CLI does
// it: `dure backend remove <ID> --json` reads what that would stop, delete and
// leave, and changes nothing; the same with `--plan <TOKEN>` carries exactly
// that out, telling each step as it begins. The CLI owns the plan and its
// refusals. What it couldn't read is null there, never empty, and an answer in
// another shape is no plan.

import { Channel, invoke } from "@tauri-apps/api/core";
import { asRecord as record } from "@/lib/payloadGuards";

/** A removal's steps, in the order they run. */
const BACKEND_REMOVAL_STAGES = [
	"settings",
	"service",
	"phones",
	"backend",
	"files",
] as const;
export type BackendRemovalStage = (typeof BACKEND_REMOVAL_STAGES)[number];

type PreparationStage = "schedules" | "agents";
interface StopAgents {
	readonly sessionIds: readonly string[];
	readonly onStage: (stage: PreparationStage) => void;
}

export interface RemovalAgent {
	readonly overSsh?: boolean;
	readonly cannotStop?: boolean;
	readonly sessionId: string;
	readonly provider: string;
	readonly cwd: string | null;
	/** The name its Run gave it there, when it has one and the server said it. */
	readonly name: string | null;
	/** Whether it is known to run; one that may still run counts as running. */
	readonly stateKnown: boolean;
}

interface SizedRelease {
	readonly name: string;
	readonly bytes: number | null;
}

/** The parts of the plan's report the app shows. */
export interface BackendRemovalPlan {
	/** Absent on a CLI predating --stop-agents. */
	readonly canStopAgents?: boolean;
	readonly pausedSchedules?: readonly string[];
	readonly stoppedAgents?: readonly RemovalAgent[];
	readonly stopTotal?: number;
	readonly stopError?: string;
	/** Stands for exactly this plan; none while it can't be carried out. */
	readonly token: string | null;
	readonly refusal: { readonly code: string; readonly message: string } | null;
	/** An earlier removal stopped halfway, and this one finishes it. */
	readonly continues: boolean;
	/** Where the Dure app keeps its data in that account, if it is there. */
	readonly app: { readonly dataFolder: string } | null;
	/** The folders on the way to Dure's files that are links. */
	readonly linked: readonly string[];
	readonly stops: {
		readonly agents: readonly RemovalAgent[] | null;
		readonly schedules: readonly string[] | null;
		readonly phones: readonly string[] | null;
		readonly teams: readonly string[] | null;
	};
	readonly removes: {
		readonly releases: readonly SizedRelease[];
		/** What an earlier cleanup of releases left there. */
		readonly leftovers: readonly SizedRelease[];
		readonly chatRuntime: { readonly bytes: number | null } | null;
		/** The `dure` command and the others beside it. */
		readonly commands: readonly string[];
		/** What starts the backend with the server. */
		readonly service: boolean;
		/** The files of Claude's and Codex's settings that Dure's entries go
		 * from. */
		readonly providerSettings: readonly string[];
	};
	readonly keeps: {
		/** By folder; null when the server's worktrees couldn't be looked through. */
		readonly worktrees: {
			readonly uncommitted: readonly string[];
			/** Git couldn't read these, or the time for the look was over. */
			readonly unread: readonly string[];
		} | null;
		readonly data: { readonly path: string } | null;
		readonly releases: KeptReleases;
		/** Some that only a command takes out which goes with the backend. */
		readonly skills: boolean;
		readonly lingering: boolean;
		readonly settingsCopies: readonly string[];
	};
	/** This computer's profiles for that server, which go with it. */
	readonly profilesHere: readonly string[];
}

/** How reading the plan ended. */
export type BackendRemovalPlanRead =
	| { readonly kind: "plan"; readonly plan: BackendRemovalPlan }
	/** The server gave no connection, so nothing there can be removed. */
	| { readonly kind: "unreachable"; readonly message: string }
	/** This computer has no profile for it any more. */
	| { readonly kind: "forgotten"; readonly message: string }
	| { readonly kind: "unread"; readonly message: string };

/** One thing a backend that a removal left running has lost, with the command
 * that brings it back. `there` is one to run on the server. */
export interface RemovalLoss {
	readonly what: "service" | "settings" | "phones";
	readonly command: string | null;
	readonly there: boolean;
}

/** The releases a removal leaves on the server, by why. */
interface KeptReleases {
	/** The releases that something there still uses. */
	readonly inUse: readonly string[];
	/** The ones of which nobody can say whether something uses them. */
	readonly untold: readonly string[];
	/** The ones whose files changed since Dure installed them. */
	readonly changed: readonly string[];
}

/** What a removal leaves on the server besides sign-ins and history. */
export interface BackendRemovalStays extends KeptReleases {
	/** The folders of releases out of their place that something still uses. */
	readonly misplaced: readonly string[];
	/** Whether the account's programs there go on after it logs out. */
	readonly lingering: boolean;
	/** The person's settings from before Dure changed them, by file. */
	readonly settingsCopies: readonly string[];
}

export type BackendRemovalOutcome =
	| {
			readonly kind: "done";
			/** Where sign-ins and history stay on the server. */
			readonly keptPath: string | null;
			/** The phones that haven't heard yet that they are cut off. */
			readonly untoldPhones: readonly string[];
			readonly stays: BackendRemovalStays;
			/** This computer's profiles for it that couldn't be taken out. */
			readonly profilesLeft: readonly string[];
	  }
	| {
			readonly kind: "failed";
			readonly code: string;
			/** The server's own code for why, when it gave one. */
			readonly reason: string | null;
			/** The CLI's English sentence, for the details. */
			readonly message: string;
			/** The last step it began; null when none is known to have begun. */
			readonly step: BackendRemovalStage | null;
			readonly lost: readonly RemovalLoss[];
	  };

const text = (value: unknown) => (typeof value === "string" ? value : null);

/** The list `read` makes of `value`, or null when it isn't one, or one of its
 * entries can't be read. */
function listOfAll<T>(
	value: unknown,
	read: (entry: unknown) => T | null,
): readonly T[] | null {
	if (!Array.isArray(value)) return null;
	const entries = value.map(read);
	return entries.every((entry): entry is T & {} => entry !== null)
		? entries
		: null;
}
const texts = (value: unknown) => listOfAll(value, text);

const bytes = (value: unknown) =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0
		? value
		: null;

/** A release by its version, as a person knows it, without the build. */
const versionOf = (id: string) => id.split("+", 1)[0] ?? id;

const release = (value: unknown): SizedRelease | null => {
	const name = text(record(value)?.name);
	return name === null ? null : { name, bytes: bytes(record(value)?.bytes) };
};

function agent(value: unknown): RemovalAgent | null {
	const entry = record(value);
	const sessionId = text(entry?.sessionId);
	const provider = text(entry?.provider);
	if (sessionId === null || provider === null) return null;
	return {
		sessionId,
		provider,
		cwd: text(entry?.cwd),
		name: text(entry?.name),
		stateKnown: entry?.stateKnown === true,
		...(entry?.overSsh === true && { overSsh: true }),
		...(entry?.cannotStop === true && { cannotStop: true }),
	};
}

/** The releases that stay, by why: their files changed, nobody can say what
 * uses them, or something does. */
function staying(value: unknown): KeptReleases {
	const stays = { inUse: [], untold: [], changed: [] } as {
		[Why in "inUse" | "untold" | "changed"]: string[];
	};
	for (const entry of Array.isArray(value) ? value.map(record) : []) {
		const name = text(entry?.name);
		if (name === null) continue;
		const uses = Array.isArray(entry?.uses) ? entry.uses : [];
		const why =
			entry?.changed === true
				? "changed"
				: uses.some((use) => record(use)?.use === "untold")
					? "untold"
					: "inUse";
		stays[why].push(versionOf(name));
	}
	return stays;
}

/** The plan in the CLI's report, or null for any other shape. */
export function backendRemovalPlanOf(
	value: unknown,
): BackendRemovalPlan | null {
	const report = record(value);
	const stops = record(report?.stops);
	const removes = record(report?.removes);
	const keeps = record(report?.keeps);
	const refusal = record(report?.refusal);
	const releases = listOfAll(removes?.releases, release);
	const leftovers = listOfAll(removes?.leftovers, release);
	if (
		report?.kind !== "dure.backend.remove.plan" ||
		!stops ||
		!keeps ||
		!releases ||
		!leftovers ||
		(report.refusal !== null && text(refusal?.code) === null)
	)
		return null;
	const worktrees = record(keeps.worktrees);
	const uncommitted = texts(worktrees?.uncommitted);
	const unread = texts(worktrees?.unread);
	const dataFolder = text(record(report.app)?.dataFolder);
	const kept = text(record(keeps.data)?.path);
	const runtime = record(removes?.chatRuntime);
	return {
		...(report.canStopAgents === true && { canStopAgents: true }),
		pausedSchedules: texts(report.pausedSchedules) ?? undefined,
		stoppedAgents: listOfAll(report.stoppedAgents, agent) ?? undefined,
		stopTotal: bytes(report.stopTotal) ?? undefined,
		stopError: text(report.stopError) ?? undefined,
		profilesHere: texts(record(report.here)?.profiles) ?? [],
		token: text(report.token),
		refusal: refusal
			? { code: text(refusal.code) ?? "", message: text(refusal.message) ?? "" }
			: null,
		continues: text(report.continues) !== null,
		app: dataFolder === null ? null : { dataFolder },
		linked: texts(report.linked) ?? [],
		stops: {
			agents: listOfAll(stops.agents, agent),
			schedules: texts(stops.schedules),
			phones: texts(stops.phones),
			teams: texts(stops.teams),
		},
		removes: {
			releases,
			leftovers,
			chatRuntime: runtime ? { bytes: bytes(runtime.bytes) } : null,
			commands: texts(removes?.commands) ?? [],
			service: removes?.service === true,
			providerSettings: texts(removes?.providerSettings) ?? [],
		},
		keeps: {
			worktrees: uncommitted && unread ? { uncommitted, unread } : null,
			data: kept === null ? null : { path: kept },
			releases: staying(keeps.releases),
			skills: keeps.skills === true,
			...leftAsTheyAre(keeps),
		},
	};
}

/** What isn't Dure's alone, so no removal touches it. */
function leftAsTheyAre(keeps: ReturnType<typeof record>) {
	return {
		lingering: keeps?.lingering === true,
		settingsCopies: texts(keeps?.settingsCopies) ?? [],
	};
}

const messageOf = (error: unknown) =>
	text(record(error)?.message) ?? String(error);

const PLAN_FAILURES: Readonly<
	Record<string, Exclude<BackendRemovalPlanRead["kind"], "plan">>
> = {
	backend_remove_ssh_failed: "unreachable",
	backend_profiles_selection_not_found: "forgotten",
	backend_profiles_config_missing: "forgotten",
};

/** What removing the backend that profile `profileId` reaches would stop,
 * delete and leave. Only the explicit list asks the CLI to prepare a new
 * plan by pausing schedules and stopping agents. Full app windows only. */
export async function readDureBackendRemovalPlan(
	profileId: string,
	stop?: StopAgents,
): Promise<BackendRemovalPlanRead> {
	try {
		const onStage = stop && new Channel<unknown>();
		if (onStage) {
			onStage.onmessage = (value) => {
				const stage = record(value)?.stage;
				if (stage === "schedules" || stage === "agents") stop.onStage(stage);
			};
		}
		const answer = await invoke("dure_backend_removal_plan", {
			profileId,
			...(stop && { stopAgents: stop.sessionIds, onStage }),
		});
		const plan = backendRemovalPlanOf(answer);
		return plan ? { kind: "plan", plan } : { kind: "unread", message: "" };
	} catch (error) {
		return {
			kind: PLAN_FAILURES[text(record(error)?.code) ?? ""] ?? "unread",
			message: messageOf(error),
		};
	}
}

const stageOf = (value: unknown) =>
	BACKEND_REMOVAL_STAGES.find((stage) => stage === value) ?? null;

const LOSSES = ["service", "settings", "phones"] as const;
function loss(value: unknown): RemovalLoss | null {
	const entry = record(value);
	const what = LOSSES.find((known) => known === entry?.what);
	return what
		? { what, command: text(entry?.command), there: entry?.there === true }
		: null;
}

/** Takes the backend that profile `profileId` reaches off its server, as the
 * plan that `token` stands for said, and then its profiles off this computer.
 * `onStage` hears each step as it begins. Full app windows only. */
export async function removeDureBackend(
	profileId: string,
	token: string,
	onStage: (stage: BackendRemovalStage) => void,
): Promise<BackendRemovalOutcome> {
	const channel = new Channel<unknown>();
	channel.onmessage = (value) => {
		const stage = stageOf(record(value)?.stage);
		if (stage) onStage(stage);
	};
	try {
		const report = record(
			await invoke("dure_backend_remove", {
				profileId,
				token,
				onStage: channel,
			}),
		);
		const keeps = record(report?.keeps);
		return {
			kind: "done",
			keptPath: text(keeps?.data),
			untoldPhones: texts(report?.untoldPhones) ?? [],
			stays: {
				...staying(keeps?.releases),
				changed: (texts(keeps?.changedReleases) ?? []).map(versionOf),
				misplaced: texts(keeps?.misplaced) ?? [],
				...leftAsTheyAre(keeps),
			},
			profilesLeft: texts(report?.profilesLeft) ?? [],
		};
	} catch (error) {
		const removal = record(record(error)?.removal);
		return {
			kind: "failed",
			code: text(record(error)?.code) ?? "",
			reason: text(removal?.reason),
			message: messageOf(error),
			step: stageOf(removal?.step),
			lost: listOfAll(removal?.lost, loss) ?? [],
		};
	}
}
