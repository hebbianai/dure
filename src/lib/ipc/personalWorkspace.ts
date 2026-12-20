// This computer's personal workspace (#2651) over the app's local link: one
// native command, `hub_personal` (`src-tauri/src/hub/personal.rs`), passes
// each of the backend's `team.*` operations on as it is.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { readTeamError } from "@/lib/team/client/contract";
import type { PersonalCalls, PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";
import { settleWithin } from "@/lib/scheduling/settleWithin";
import type { TeamOutcome } from "@/lib/team/teamModel";

type Operation = "status" | "switch" | "query" | "command" | "watch" | "agents";

const call = (operation: Operation, body: Record<string, unknown>) =>
	invoke<unknown>("hub_personal", { operation, body });

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

/** What the backend says of the person's personal workspace. */
export interface PersonalSpaceStatus {
	/** This computer's backend has one: Settings shows its switch. */
	offered: boolean;
	/** Its switch: the person turned it on. Off until they do. */
	on: boolean;
	/** While it is on and open: which it is, and who its person is. */
	workspace?: PersonalWorkspaceFacts;
	/** On, and it could not be opened. */
	unavailable?: boolean;
}

/** How long the backend's word is waited for: it opens the workspace, and
 * founds it the first time, before it answers. */
const ANSWER_MS = 30_000;

export const personalCalls: PersonalCalls = {
	query: (query) => call("query", { query }),
	command: (command) => call("command", { command }),
	watch: (cursor, limit) => call("watch", { limit, ...(cursor === undefined ? {} : { cursor }) }),
	agents: ({ agents, principals }) => call("agents", { agents, principals }),
};

/** The status in a `team.status` answer, when it reads as one. */
export function readPersonalStatus(value: unknown): PersonalSpaceStatus | undefined {
	const personal = record(record(value)?.personal);
	if (!personal || typeof personal.on !== "boolean") return undefined;
	if (!personal.on) return { offered: true, on: false };
	const { organizationId, person } = personal;
	if (typeof organizationId === "string" && typeof person === "string")
		return { offered: true, on: true, workspace: { organization: organizationId, person } };
	return { offered: true, on: true, unavailable: true };
}

/** What a backend from before the personal workspace says, by its want of
 * the operation: there is none to turn on. */
const NONE: PersonalSpaceStatus = { offered: false, on: false };

/** The backend's `team.status` answer, as it came. */
export const readPersonalAnswer = () => call("status", {});

/** The backend's word on the workspace; `undefined` when it could not say,
 * or did not within `ANSWER_MS`, such as a backend still coming up. */
export async function personalSpace(): Promise<PersonalSpaceStatus | undefined> {
	try {
		const read = await settleWithin(readPersonalAnswer(), ANSWER_MS, undefined);
		return readPersonalStatus(read);
	} catch (error) {
		return readTeamError(error).refused.reason === "hosting.update" ? NONE : undefined;
	}
}

/** Turns the workspace on or off. Taken, the backend keeps it, and every
 * window hears of it. */
export async function turnPersonal(on: boolean): Promise<TeamOutcome> {
	try {
		await call("switch", { on });
		return { taken: true };
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
}

/** Each time a window turned the workspace on or off. */
export const onPersonalTurned = (changed: (news: { off: boolean }) => void): Promise<() => void> =>
	listen<unknown>("hub://personal-switch", ({ payload }) => changed({ off: record(payload)?.on === false }));
