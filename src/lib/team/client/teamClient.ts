// The one port the Channels view's client state talks through: the
// organizations this app has joined, and for each a query, a command and a
// watch. What crosses it is typed: the device client of lane K2 hands over
// only what Rust verified, read at the boundary by `contract.ts`, and never
// a raw host document. `fakeTeamClient.ts` implements it in memory.
import type {
	TeamAgain,
	TeamAnswer,
	TeamCommand,
	TeamQuery,
	TeamRefused,
	TeamReply,
	TeamUnsentChange,
	TeamWatched,
} from "@/lib/team/client/contract";
import type { ConversationId, OrganizationId, PrincipalId, TeamSignedAgain } from "@/lib/team/teamModel";

/** An organization this app has joined, as the device keeps its record. */
export interface JoinedWorkspace {
	id: OrganizationId;
	/** Who this app is there. */
	principal: PrincipalId;
	/** Its name: the one the person saw when they created or joined it, as
	 * the device's record keeps it; for a record kept before names were, the
	 * host's hello's. Whether it is the person's own comes from the hello. */
	name?: string;
	personal?: boolean;
	/** Whether the system asks the person to confirm it's them before what
	 * needs their presence, such as a reset of this app's record. */
	prompts?: boolean;
	/** Whether this device can sign management there: an owner's changes,
	 * an invite. Elsewhere it reads, posts and leaves only. */
	manages?: boolean;
	/** The person created it, and so is an owner: known before the log says
	 * who is in. */
	founded?: boolean;
}

/** A message as the view shows it, by what names it to the host. */
export interface TeamShownMessage {
	conversation: ConversationId;
	seq: number;
	/** The root of the thread it is a reply in. */
	thread?: number;
	target: { author: PrincipalId; clientId: string };
}

export interface TeamClient {
	workspaces(): Promise<readonly JoinedWorkspace[]>;
	/** The host's answer, or its refusal. Rejects only when the host cannot
	 * be reached. */
	query(organization: OrganizationId, query: TeamQuery): Promise<TeamAnswer | TeamRefused>;
	command(organization: OrganizationId, command: TeamCommand): Promise<TeamReply | TeamRefused>;
	/** Watches the organization from where the device client left off: the
	 * cursor stays with it. Hands over each batch as it comes; `gap` means
	 * read again what is shown. A personal workspace is watched on only once
	 * what `onWatched` returned is done. Returns the way to stop. */
	watch(organization: OrganizationId, onWatched: (watched: TeamWatched) => unknown): () => void;
	/** Resets this app's record of what it checked in the organization, while
	 * it does not hold, once the person confirmed it. */
	resetMemory(organization: OrganizationId): Promise<TeamReply | TeamRefused>;
	/** Signs again the person's own changes the host lost, under the
	 * system's prompt for each batch (#1402). */
	signAgain(organization: OrganizationId): Promise<TeamSignedAgain | TeamRefused>;
	/** What the host's hello says of the organization: its name. */
	hello(organization: OrganizationId): Promise<{ name: string } | TeamRefused>;
	/** The changes the person made there that the host has not answered,
	 * the one made first first. */
	unsent(organization: OrganizationId): Promise<readonly TeamUnsentChange[] | TeamRefused>;
	/** Sends the change kept for the person's message `message` (its client
	 * id) again, as it went; `null` when none is kept. */
	tryAgain(organization: OrganizationId, message: string): Promise<TeamReply | TeamRefused | null>;
	/** Sends every kept change again, in order, until one gets no answer;
	 * those in the conversations `except` stay. */
	tryAllAgain(organization: OrganizationId, except: readonly ConversationId[]): Promise<TeamAgain | TeamRefused>;
	/** For a client that also keeps the posts that did not go out: lets go of
	 * the one under the client id `message`. */
	letGo?(organization: OrganizationId, message: string): Promise<void>;
	/** Calls `listener` each time what `unsent` lists changed, in any window,
	 * until the returned function is called. */
	onUnsent?(organization: OrganizationId, listener: () => void): () => void;
	/** Takes someone else's message down, as an owner, once the person
	 * confirmed it at the system's prompt: the one the view shows, named by
	 * its author and client id, in the thread it shows it in. */
	takeDown(organization: OrganizationId, message: TeamShownMessage): Promise<TeamReply | TeamRefused>;
}
