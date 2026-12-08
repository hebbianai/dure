// The one port the Channels view's client state talks through: the
// organizations this app has joined, and for each a query, a command and a
// watch, carrying the team contract's documents (`contract.ts` reads what
// comes back). The device client of lane K2 implements it over the hub;
// `fakeTeamClient.ts` implements it in memory.
import type { TeamCommand, TeamQuery } from "@/lib/team/client/contract";
import type { OrganizationId, PrincipalId } from "@/lib/team/teamModel";

/** An organization this app has joined, as the device keeps its record. */
export interface JoinedWorkspace {
	id: OrganizationId;
	name: string;
	/** The person's own organization. */
	personal: boolean;
	/** Who this app is there. */
	principal: PrincipalId;
}

export interface TeamClient {
	workspaces(): Promise<readonly JoinedWorkspace[]>;
	/** The host's answer document, or its refusal. Rejects only when the
	 * host cannot be reached. */
	query(organization: OrganizationId, query: TeamQuery): Promise<unknown>;
	command(organization: OrganizationId, command: TeamCommand): Promise<unknown>;
	/** Watches the organization's log after `after`, handing over each
	 * `watched` answer document as it comes. Returns the way to stop. */
	watch(
		organization: OrganizationId,
		after: number,
		onWatched: (document: unknown) => void,
	): () => void;
}
