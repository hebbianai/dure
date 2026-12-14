// The team client while team chat is off on this computer: it lists the
// workspaces this device keeps, from its own records, so that Settings can
// show them and what may still be done with them. It asks no host.
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamRefused } from "@/lib/team/client/contract";

const OFF: TeamRefused = { refused: { reason: "hosting.off" } };
const off = async () => OFF;

export function createPausedTeamClient(client: Pick<TeamClient, "workspaces">): TeamClient {
	return {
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
}
