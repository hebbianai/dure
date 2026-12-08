// What the Channels view reads: an organization's conversations, messages
// and members as the team host reports them to one person (#1286 design v2,
// sections 9 to 12). Field names follow the core's serde forms in
// `crates/dure-app/team` (camelCase), so a client fills these from the wire
// without renaming. Where the core does not model a thing yet (the
// directory, milestones, a question's spec) the shape follows the design.
import type {
	DecisionAnswerProjection,
	DecisionResponseProjection,
} from "@/lib/interactions/interactionProjection";
import type { Provider } from "@/types";

/** Ids are opaque tokens the core issues; nothing here parses them. */
export type PrincipalId = string;
export type OrganizationId = string;
export type ConversationId = string;

interface TeamOrganization {
	id: OrganizationId;
	name: string;
	/** The person's own organization: only they and their agents are in it. */
	personal: boolean;
}

/** What an agent's home publishes about it, never stored by the host
 * (design 9.1). */
export type TeamAgentLiveState =
	| "working"
	| "waiting"
	| "needs_owner"
	| "offline";

interface PrincipalCommon {
	id: PrincipalId;
	name: string;
	/** What a mention is written as, without the `@`. */
	handle: string;
}

export interface TeamPerson extends PrincipalCommon {
	kind: "person";
}

export interface TeamAgent extends PrincipalCommon {
	kind: "agent";
	owner: PrincipalId;
	/** The agent that manages it, from the one backend-owned manager link
	 * (design 9.8). A link to another owner's agent carries no authority and
	 * is shown as outside the tree. */
	manager?: PrincipalId;
	provider?: Provider;
	state?: TeamAgentLiveState;
	/** Who its owner lets mention it, as the host publishes the owner's
	 * setting (design 9.6). Owner only for an agent that skips permission
	 * prompts. */
	mentionableBy?: "members" | "owner" | "nobody";
}

export type TeamPrincipal = TeamPerson | TeamAgent;

export interface TeamConversation {
	id: ConversationId;
	kind: "channel" | "dm";
	visibility: "open" | "private";
	/** A channel's name. A direct conversation has none. */
	name?: string;
	/** A direct conversation's two parties. */
	parties?: readonly [PrincipalId, PrincipalId];
	lastSeq: number;
}

/** A conversation as its reader lists it (`host::read::Listed`), with the
 * actions the host grants the reader there (`Query::Granted`): a client
 * shows the controls this lists and no others. */
export interface TeamListedConversation {
	conversation: TeamConversation;
	lastReadSeq: number;
	unread: number;
	/** Counted up to `MAX_MENTIONS_COUNTED`; that many means "or more". */
	mentions: number;
	granted: readonly string[];
}

interface TeamReaction {
	emoji: string;
	by: readonly PrincipalId[];
}

export interface TeamAttachment {
	id: string;
	name: string;
	mediaType: string;
	bytes: number;
	sha256: string;
}

/** One agent a message did not reach. `reason` is the core's limit name
 * (`agent.incoming`, `conversation.agent_run`, ...) or what became of the
 * delivery (`delivery.refused`, `delivery.expired`). */
interface TeamNotDelivered {
	agent: PrincipalId;
	reason: string;
	/** When the reason ends, when a time says so. */
	untilMs?: number;
}

/** A message of kind `question` (design 9.5): the one option shape and
 * answer shape Dure already uses for Decisions. */
export interface TeamQuestion {
	response: DecisionResponseProjection;
	/** Who may answer. By default only the asking agent's owner. */
	answerers: readonly PrincipalId[] | "members";
	answer?: {
		by: PrincipalId;
		value: DecisionAnswerProjection;
		atMs: number;
	};
}

export interface TeamMessage {
	id: string;
	conversation: ConversationId;
	seq: number;
	/** The top-level message this one replies to. */
	threadRoot?: number;
	author: PrincipalId;
	/** The people an authoring agent's turn was bounded by, besides its
	 * owner: whom it was acting for. */
	onBehalfOf?: readonly PrincipalId[];
	/** Empty once deleted. */
	body: string;
	mentions: readonly PrincipalId[];
	clientId: string;
	createdAtMs: number;
	editedAtMs?: number;
	deletedAtMs?: number;
	/** How many replies a top-level message has. */
	replies: number;
	reactions?: readonly TeamReaction[];
	attachments?: readonly TeamAttachment[];
	notDelivered?: readonly TeamNotDelivered[];
	question?: TeamQuestion;
}

/** What an agent did, as members may see it (design 10): a kind from the
 * kind table and only that kind's fixed fields. Never free text. */
export interface TeamMilestone {
	id: string;
	agent: PrincipalId;
	kind: string;
	atMs: number;
	evidence: "observed" | "reported";
	conversation: ConversationId;
	/** The thread the agent's turn came from. */
	threadRoot?: number;
	fields: Readonly<Record<string, string>>;
}

/** Everything the Channels view shows to one person. */
export interface TeamChannelsSnapshot {
	viewer: PrincipalId;
	/** The person's own organization first. */
	organizations: readonly TeamOrganization[];
	/** Who belongs to each organization: whom a direct conversation can
	 * be started with there. */
	organizationMembers: Readonly<Record<OrganizationId, readonly PrincipalId[]>>;
	directory: Readonly<Record<PrincipalId, TeamPrincipal>>;
	conversations: Readonly<
		Record<OrganizationId, readonly TeamListedConversation[]>
	>;
	members: Readonly<Record<ConversationId, readonly PrincipalId[]>>;
	/** Top-level messages and replies, in sequence order. */
	messages: Readonly<Record<ConversationId, readonly TeamMessage[]>>;
	milestones: Readonly<Record<ConversationId, readonly TeamMilestone[]>>;
}

/** A file the composer holds until the message is posted. */
export interface TeamDraftFile {
	fileName: string;
	mediaType: string;
	bytes: number;
}

/** A post as the composer hands it over: the text, the principals chosen in
 * the composer as mentions, and the files. */
interface TeamDraft {
	body: string;
	mentions: readonly PrincipalId[];
	files: readonly TeamDraftFile[];
}

/** Why the host did not take what the composer sent, or took it with a
 * limit. `reason` is a refusal or limit name; the notice table says it. */
export interface TeamComposerNotice {
	reason: string;
	untilMs?: number;
}

/** What the view asks of whoever holds the organization: the fixture now,
 * the backend's team contract once it is wired. Each resolves when the host
 * answered; a refusal comes back as a notice for the composer. */
export interface TeamChannelsActions {
	post(
		conversation: ConversationId,
		draft: TeamDraft,
		threadRoot?: number,
	): Promise<TeamComposerNotice | undefined>;
	edit(conversation: ConversationId, seq: number, body: string): Promise<void>;
	remove(conversation: ConversationId, seq: number): Promise<void>;
	react(
		conversation: ConversationId,
		seq: number,
		emoji: string,
		on: boolean,
	): Promise<void>;
	answer(
		conversation: ConversationId,
		seq: number,
		value: DecisionAnswerProjection,
	): Promise<void>;
	markRead(conversation: ConversationId, seq: number): Promise<void>;
	/** The bytes of one attachment, for an inline image. */
	readAttachment(
		conversation: ConversationId,
		attachment: TeamAttachment,
	): Promise<{ mime: string; dataB64: string }>;
	openAttachment(conversation: ConversationId, attachment: TeamAttachment): void;
	/** Starts a channel; the view shows it once it exists. */
	createChannel(organization: OrganizationId): Promise<ConversationId | undefined>;
	/** The direct conversation with `principal`, opened if there is none. */
	openDirectMessage(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<ConversationId>;
}

export interface TeamChannelsSource {
	snapshot: TeamChannelsSnapshot;
	actions: TeamChannelsActions;
}

export function principalName(
	directory: TeamChannelsSnapshot["directory"],
	id: PrincipalId,
): string {
	return directory[id]?.name ?? id;
}

/** The conversation's title as a person reads it: a channel's name, or the
 * other party of a direct conversation. */
export function conversationTitle(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	conversation: TeamConversation,
): string {
	if (conversation.kind === "channel") return conversation.name ?? "";
	const other =
		conversation.parties?.find((party) => party !== snapshot.viewer) ??
		snapshot.viewer;
	return principalName(snapshot.directory, other);
}

/** The other party of a direct conversation, if it is one. */
export function dmPartner(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	conversation: TeamConversation,
): TeamPrincipal | undefined {
	if (conversation.kind !== "dm") return undefined;
	const other = conversation.parties?.find((party) => party !== snapshot.viewer);
	return other === undefined ? undefined : snapshot.directory[other];
}
