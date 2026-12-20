// The team client while team chat is off on this computer: it lists the
// workspaces this device keeps, from its own records, so that Settings can
// show them and what may still be done with them. It asks no host.
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamRefused } from "@/lib/team/client/contract";

const OFF: TeamRefused = { refused: { reason: "hosting.off" } };
const off = async () => OFF;

/** The clients of team chat turned off, each with whether it also serves
 * this computer's personal workspace, which that switch leaves on. */
const pausedClients = new WeakMap<object, { personal: boolean }>();

/** Whether this is the client of team chat turned off. */
export function isPausedTeamClient(client: object): boolean {
	return pausedClients.has(client);
}

/** Whether the client of team chat turned off also serves this computer's
 * personal workspace, whose messages still alert (#2651). */
export function servesPersonalWhilePaused(client: object): boolean {
	return pausedClients.get(client)?.personal === true;
}

/** Counts `client` as team chat's while it is off: one that also serves
 * this computer's personal workspace. */
export function pausedLike(client: TeamClient): TeamClient {
	pausedClients.set(client, { personal: true });
	return client;
}

export function createPausedTeamClient(client: Pick<TeamClient, "workspaces">): TeamClient {
	const paused: TeamClient = {
		workspaces: client.workspaces,
		query: off,
		command: off,
		watch: () => () => {},
		resetMemory: off,
		signAgain: off,
		hello: off,
		unsent: off,
		tryAgain: off,
		tryAllAgain: off,
		takeDown: off,
	};
	pausedClients.set(paused, { personal: false });
	return paused;
}
