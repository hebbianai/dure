// What `dure backend remove <ID> --json` says about removing the backend on an
// SSH Host (#2245), read for the person: what stops, what is freed, what stays,
// and why it can't be removed now. The CLI owns the plan and its refusals; a
// list it couldn't read is null, never empty.
import { create } from "zustand";

interface RemovalAgent {
	readonly sessionId: string;
	readonly provider: string;
	readonly cwd: string | null;
	/** The name its Run gave it there, when it has one and the server said it. */
	readonly name: string | null;
	/** Whether it is known to run; one that may still run counts as running. */
	readonly stateKnown: boolean;
}

/** The parts of the plan's report the app shows. */
export interface BackendRemovalPlan {
	readonly refusal: { readonly code: string; readonly message: string } | null;
	/** Where the Dure app keeps its data in that account, if it is there. */
	readonly app: { readonly dataFolder: string } | null;
	readonly stops: {
		readonly agents: readonly RemovalAgent[] | null;
		readonly schedules: readonly string[] | null;
		readonly phones: readonly string[] | null;
		readonly teams: readonly string[] | null;
	};
	readonly removes: {
		readonly releases: readonly {
			readonly name: string;
			readonly bytes: number | null;
		}[];
		readonly chatRuntime: { readonly bytes: number | null } | null;
	};
	readonly keeps: {
		/** By folder; null when the server's worktrees couldn't be looked through. */
		readonly worktrees: {
			readonly uncommitted: readonly string[];
			/** Git couldn't read these, or the time for the look was over. */
			readonly unread: readonly string[];
		} | null;
		readonly data: { readonly path: string } | null;
	};
}

/** How reading the plan ended. */
export type BackendRemovalPlanRead =
	| { readonly kind: "plan"; readonly plan: BackendRemovalPlan }
	/** The server gave no connection, so nothing there can be removed. */
	| { readonly kind: "unreachable"; readonly message: string }
	| { readonly kind: "unread"; readonly message: string };

/** Why a backend can't be removed as things stand. Running agents are no
 * refusal here: the person can tick that they stop. */
export type BackendRemovalRefusal =
	| "team"
	| "app"
	| "update"
	| "pinned"
	| "system"
	| "unknown";

const REFUSALS: Readonly<Record<string, BackendRemovalRefusal>> = {
	backend_remove_team_hosted: "team",
	backend_remove_app_installed: "app",
	backend_remove_update_first: "update",
	backend_remove_other_backend: "pinned",
	backend_remove_host_unsupported: "system",
};

export function backendRemovalRefusal({
	refusal,
	stops,
}: BackendRemovalPlan): BackendRemovalRefusal | null {
	if (refusal === null) return null;
	if (refusal.code === "backend_remove_agents_running" && stops.agents !== null)
		return null;
	return REFUSALS[refusal.code] ?? "unknown";
}

/** The bytes a removal frees, or null when the server couldn't size a part. */
export function removalFreesBytes({
	removes,
}: BackendRemovalPlan): number | null {
	const sizes = [
		...removes.releases.map(({ bytes }) => bytes),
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

/** A removal's steps, in the order they run. */
export type BackendRemovalStage =
	| "agents"
	| "settings"
	| "service"
	| "phones"
	| "backend"
	| "files";

/** Where the removal of a backend stands, from this window. */
export type BackendRemovalRun =
	| { readonly phase: "running"; readonly stage: BackendRemovalStage | null }
	| { readonly phase: "done"; readonly keptPath: string }
	/** It stopped at `stage`, and what went before it stays done. */
	| {
			readonly phase: "stopped";
			readonly stage: BackendRemovalStage;
			readonly detail: string;
	  };

/** What a removal that stopped at a step leaves: a backend that still runs,
 * one that is stopped with its files there, or only some of its files. */
export function removalLeft(
	stage: BackendRemovalStage,
): "running" | "stopped" | "files" {
	switch (stage) {
		case "agents":
		case "settings":
		case "service":
			return "running";
		case "phones":
		case "backend":
			return "stopped";
		case "files":
			return "files";
	}
}

interface BackendRemovalState {
	/** Each backend's latest removal, by profile ID, and after it is gone by its
	 * Host's `hostRunKey`. */
	readonly runs: Readonly<Record<string, BackendRemovalRun>>;
}

export const useBackendRemovalStore = create<BackendRemovalState>(() => ({
	runs: {},
}));

/** What Settings → Backends needs to remove a backend. Without it the page
 * offers no removal. */
export interface BackendRemoval {
	readonly readPlan: (profileId: string) => Promise<BackendRemovalPlanRead>;
	readonly remove: (
		profileId: string,
		options: { readonly stopAgents: boolean },
	) => void;
	/** Takes the backend's profile, its pinned key, its link and its consents
	 * off this computer; nothing on the server changes. */
	readonly forget: (profileId: string) => void;
}
