// This device's list of the workspaces it joined, as a team client store
// holds it: read from the device's own records, which may not be readable
// for a moment, and carried from one store to the next when team chat is
// turned on or off, so that no workspace leaves its place meanwhile.
import { MAX_RETRY_MS } from "@/lib/team/client/pacing";
import type { JoinedWorkspace, TeamClient } from "@/lib/team/client/teamClient";
import {
	emptyWorkspace,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { OrganizationId } from "@/lib/team/teamModel";

export interface JoinedList {
	/** Joined workspaces in the order the device lists them. */
	workspaces: ReadonlyMap<OrganizationId, WorkspaceState>;
	/** The device listed them: until then, none is known to be missing. */
	read: boolean;
}

/** A workspace of which everything is read anew, but for what nothing else
 * keeps: a name only its host gave, and the words of what was refused. */
export const anew = (
	workspace: JoinedWorkspace,
	held: WorkspaceState | undefined,
): WorkspaceState => ({
	...emptyWorkspace({
		...workspace,
		name: workspace.name ?? held?.workspace.name,
	}),
	refused: held?.refused ?? [],
});

/** What a new store starts from: the workspaces of the store `before` it,
 * named and in their place, with nothing of what is in them. */
export const carried = (before: JoinedList | undefined): JoinedList => ({
	workspaces: new Map(
		[...(before?.workspaces ?? [])].map(([id, held]) => [
			id,
			anew(held.workspace, held),
		]),
	),
	read: before?.read ?? false,
});

/** The device's list, asked for again, waiting longer each time, until it
 * can be read. Until then nothing says there is no workspace. Nothing where
 * the store stopped or started again meanwhile (`current`). */
export async function readJoined(
	client: Pick<TeamClient, "workspaces">,
	retryMs: number,
	current: () => boolean,
): Promise<readonly JoinedWorkspace[] | undefined> {
	for (let wait = retryMs; ; wait = Math.min(wait * 2, MAX_RETRY_MS)) {
		try {
			const joined = await client.workspaces();
			return current() ? joined : undefined;
		} catch {
			await new Promise((resume) => setTimeout(resume, wait));
		}
		if (!current()) return undefined;
	}
}
