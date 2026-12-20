// One TeamClient over two: this computer's personal workspace (#2651) and
// the team link's workspaces. Each call goes to the one that holds the
// workspace it names, and the list is the personal one's first.
import type { TeamRefused } from "@/lib/team/client/contract";
import { isPausedTeamClient, pausedLike } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { OrganizationId } from "@/lib/team/teamModel";

const ELSEWHERE: TeamRefused = { refused: { reason: "unknown_organization" } };
const elsewhere = async () => ELSEWHERE;

/** `personal`, which holds `organization` alone, beside `other`, the team
 * link's client, when there is one. A list either can't give is no list:
 * every workspace stays as it was held. */
export function withPersonalTeamClient(
	personal: { organization: OrganizationId; client: TeamClient },
	other?: TeamClient,
): TeamClient {
	const mine = (organization: OrganizationId) => organization === personal.organization;
	const of = (organization: OrganizationId): TeamClient | undefined =>
		mine(organization) ? personal.client : other;
	const combined: TeamClient = {
		workspaces: async () => {
			const [held, theirs] = await Promise.all([
				personal.client.workspaces(),
				other ? other.workspaces() : Promise.resolve([]),
			]);
			return [...held, ...theirs.filter((workspace) => !mine(workspace.id))];
		},
		query: (organization, query) => of(organization)?.query(organization, query) ?? elsewhere(),
		command: (organization, command) => of(organization)?.command(organization, command) ?? elsewhere(),
		watch: (organization, onWatched) => of(organization)?.watch(organization, onWatched) ?? (() => {}),
		resetMemory: (organization) => of(organization)?.resetMemory(organization) ?? elsewhere(),
		signAgain: (organization) => of(organization)?.signAgain(organization) ?? elsewhere(),
		hello: (organization) => of(organization)?.hello(organization) ?? elsewhere(),
		unsent: (organization) => of(organization)?.unsent(organization) ?? elsewhere(),
		tryAgain: (organization, message) => of(organization)?.tryAgain(organization, message) ?? elsewhere(),
		tryAllAgain: (organization, except) => of(organization)?.tryAllAgain(organization, except) ?? elsewhere(),
		letGo: async (organization, message) => of(organization)?.letGo?.(organization, message),
		onUnsent: (organization, listener) => of(organization)?.onUnsent?.(organization, listener) ?? (() => {}),
		takeDown: (organization, message) => of(organization)?.takeDown(organization, message) ?? elsewhere(),
	};
	// Team chat off is still off: nothing of the team link's alerts.
	return other && isPausedTeamClient(other) ? pausedLike(combined) : combined;
}
