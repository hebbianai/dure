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

declare const conversationKeyBrand: unique symbol;

/** A conversation as this window names it: by its workspace and its id
 * there. A host gives its own conversations their ids, so an id alone names
 * one only among that host's: every map, selection, draft and request of the
 * window takes this key, and nothing looks a workspace up from an id. A
 * string, so that a Map finds it, but typed as no string: neither passes for
 * the other. */
export interface ConversationKey {
	readonly [conversationKeyBrand]: true;
}

/** Made where a host's answer enters the window, and nowhere by hand. */
export function conversationKey(organization: OrganizationId, conversation: ConversationId): ConversationKey {
	return JSON.stringify([organization, conversation]) as unknown as ConversationKey;
}

/** What a key names, for a request to that workspace's host. */
export function conversationOf(key: ConversationKey): {
	organization: OrganizationId;
	conversation: ConversationId;
} {
	const [organization, conversation] = JSON.parse(String(key)) as [OrganizationId, ConversationId];
	return { organization, conversation };
}

interface TeamOrganization {
	id: OrganizationId;
	/** Its name and whether it is the person's own come from the host's
	 * hello: unknown until then, when the view names it by its id. */
	name?: string;
	/** The person's own organization: only they and their agents are in it. */
	personal?: boolean;
	/** The actions the host grants the reader on the organization itself,
	 * such as `conversation.create` and `dm.open`. */
	granted: readonly string[];
	/** Its host keeps which message a message answers: one can be replied
	 * to in a direct conversation there. */
	answers?: true;
	/** What the person calls the server its host runs on; absent for this
	 * computer's. */
	server?: string;
	/** This app's own record of what it checked there was changed outside
	 * it: nothing shows as signed until the person resets it. `prompt` says
	 * whether the system then asks them to confirm it's them, as it does on
	 * a device whose keys only this app reaches. */
	memoryBroken?: { prompt: boolean };
	/** The reader is an owner, as far as this app knows: "ask an owner" is
	 * no advice to one. */
	owner?: true;
	/** The host shows another membership than the log this app followed. */
	membershipConflict?: true;
	/** Some conversations are not listed, because the host tells of them as
	 * another place than this app remembers. */
	leftOut?: true;
	/** Some direct conversations are not listed, because nothing in them could
	 * be checked: no message there verified, and the person did not open
	 * them (D0 8.3). */
	unchecked?: true;
	/** The host was put back from an older copy, and this app has something
	 * to tell of it. */
	restored?: TeamRestored;
	/** Who is in comes from the log this app kept while the host is behind:
	 * it may be out of date. */
	peopleOutOfDate?: true;
	/** The host has what it lost again: the notice says so, once. */
	restoreEnded?: true;
}

/** Someone a lost change names, by the display name and handle of the entry
 * that let them in: no id is shown. `principal` is for the ordinary actions. */
export interface TeamNamed {
	principal: PrincipalId;
	handle: string;
	/** Absent where it is not one a person can read. */
	name?: string;
}

/** A change the host lost when it was put back from an older copy, as this
 * app had it (D0 4.1 rule 4). */
export interface TeamLostChange {
	kind: "removal" | "admission" | "leave";
	person: TeamNamed;
	/** Who made it; none for a leave, which its person made. */
	by?: TeamNamed;
	/** What may be done about it with the ordinary actions, where the log
	 * allows it now: remove the person again, or invite them again. */
	action?: "remove" | "invite";
}

/** What this app tells of a host that went back, while there is something
 * to tell. */
export interface TeamRestored {
	/** What the host lost can't be told: the log this app kept does not
	 * reach what it followed. */
	cannotTell?: true;
	lost: readonly TeamLostChange[];
	/** This app gives the host back what it lost. */
	sending?: true;
	/** The host keeps no more of the changes this app made that it lost. */
	setAsideRefused?: true;
	/** What the person may sign again of their own changes it lost. */
	own?: TeamOwnAgain;
	/** Nobody this app counts as an owner is an owner on the host's log:
	 * the workspace has to be made anew. */
	noOwnerLeft?: true;
}

/** What signing again came to: how many went; whether the host's log moved
 * meanwhile; or why nothing could be signed when it was worked out. */
export interface TeamSignedAgain {
	signed: number;
	moved?: true;
	unsigned?: "unread" | "notAnOwner" | "nothing";
	/** It stopped partway, after `signed`: why. */
	stopped?: TeamNotice;
}

/** What the person may sign again of their own changes a host lost (#1402). */
export type TeamOwnAgain =
	/** These, as they will be signed, removals first; and those that can't be. */
	| { state: "sign"; changes: readonly TeamOwnChange[]; cannot: readonly TeamCannot[] }
	/** The person is no owner on the host's log; how they come back. */
	| { state: "notAnOwner"; back?: { by: "owner"; owner: TeamNamed } | { by: "newInvite" } }
	/** Not everything beside the host's log was read yet. */
	| { state: "unread" };

export interface TeamOwnChange {
	kind: "removal" | "admission";
	person: TeamNamed;
	/** The role an admission gives. */
	role?: TeamRole;
}

export interface TeamCannot {
	change: TeamOwnChange;
	why: "seenGone" | "taken" | "usedThere" | "handleTaken" | "ownerUnbound" | "notAllowed" | "unknownRole";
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

/** A person's role in a workspace, by the log's word for it. */
export type TeamRole = "member" | "owner" | "viewer";

export interface TeamPerson extends PrincipalCommon {
	kind: "person";
	/** As the log this app followed has it. A role this build has no word
	 * for reads as a member's. */
	role?: TeamRole;
	/** No longer in the organization: named on what they wrote, and in no
	 * list of who is in. */
	gone?: true;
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
	/** Its id on this computer's backend, where that backend hosts the
	 * personal workspace it is in (#2651). */
	agentId?: string;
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
	/** Retention removed every message up to here. */
	purgedThrough?: number;
}

/** What the reader chose to be alerted by in one conversation, as the host
 * keeps it (`notify::NotificationPref`). A level this build has no word for
 * reads as `unknown`. */
export interface TeamNotificationPref {
	level: "all" | "mentions" | "none" | "unknown";
	/** Nothing alerts the reader there before this time. */
	mutedUntilMs?: number;
}

/** A conversation as its reader lists it (`host::read::Listed`), with the
 * actions the host grants the reader there (`Query::Granted`): a client
 * shows the controls this lists and no others. */
export interface TeamListedConversation {
	key: ConversationKey;
	conversation: TeamConversation;
	lastReadSeq: number;
	unread: number;
	/** Counted up to `MAX_MENTIONS_COUNTED`; that many means "or more". */
	mentions: number;
	/** What the reader chose here, when they chose. */
	notifications?: TeamNotificationPref;
	granted: readonly string[];
	/** The host tells of it as another place than this app holds it as: its
	 * kind, who may read it or who it is between. It shows as held. */
	placeNotice?: TeamPlaceNotice;
}

/** What a conversation says where its host tells of it as another place:
 * `closed`, nothing is written there before the person says so (others may
 * be able to read it); `told`, only a line. */
export type TeamPlaceNotice = "closed" | "told";

export interface TeamReaction {
	emoji: string;
	by: readonly PrincipalId[];
}

export interface AttachmentStream {
	src: string;
	release(): void;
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
export interface TeamNotDelivered {
	agent: PrincipalId;
	reason: string;
	/** When the reason ends, when a time says so. */
	untilMs?: number;
}

/** One choice an agent offers: the option shape Dure's Decisions use. */
export type TeamAskOption = Extract<DecisionResponseProjection, { kind: "select" }>["options"][number];

/** One field an agent asks the person to fill in, with what it filled in
 * already. */
export interface TeamAskField {
	id: string;
	label: string;
	value?: string;
}

/** What an agent's message asks for (#2651): choices, in the shape Dure's
 * Decisions use, or up to four fields. `secret`: from `dure secret run`
 * (#2843), a password, key or code for one command, given once to this
 * computer's backend, which hands it to that command in the variable
 * `name`; it never enters the conversation. `secretElsewhere`: such a value,
 * given in Work on the agent's own computer, of which a phone is told no
 * more (#3487). `unknown`: a form this build can't draw, which a newer Dure
 * can answer. */
export type TeamAskResponse =
	| Extract<DecisionResponseProjection, { kind: "select" }>
	| { kind: "fields"; fields: readonly TeamAskField[] }
	| { kind: "secret"; label: string; name: string; command: string; folder: string }
	| { kind: "secretElsewhere" }
	| { kind: "unknown" };

/** What the person chose or filled in for a question. `unknown`: a form this
 * build can't read; it is still an answer given that way, not in words. */
export type TeamAnswerValue =
	| Extract<DecisionAnswerProjection, { kind: "select" }>
	| { kind: "fields"; values: readonly { id: string; value: string }[] }
	| { kind: "secret"; given: boolean }
	| { kind: "unknown" };

/** What this build sends as an answer: a form it can read. That a secret
 * was given is said by the backend that holds it alone: a window only
 * declines one. */
export type TeamAnswerGiven =
	| Exclude<TeamAnswerValue, { kind: "unknown" } | { kind: "secret" }>
	| { kind: "secret"; given: false };

/** Where a value the person gave stands, as this computer's backend holds
 * it (#2843). Timed answers keep their end across a restart.
 * `unknown`: a state this build has no word for. */
export interface TeamHeldSecret {
	phoneName?: string;
	seq: number;
	givenAtMs: number;
	untilMs: number;
	timed?: true;
	state: "held" | "stopped" | "used" | "taken_back" | "time_up" | "unknown";
	endedAtMs?: number;
}

/** A password or key kept on this computer for a project (#4625): what is
 * told of it, never the value. */
export interface KeptValue {
	id: string;
	label: string;
	project: string;
	/** When it was last given and to whom. Whether a command then used it is
	 * the card's to say. */
	lastGiven?: { atMs: number; agent: string };
	/** Forgotten, and its value could not be removed yet. */
	removing?: true;
	computer?: string;
	/** Latest possible remote use while a removal awaits confirmation. */
	pendingUntilMs?: number;
}

/** What the person gives: a typed value, one to keep too under the label
 * `keep`, or the kept value `entry`; the last two for the agent only while it
 * is in `project`, as the person was shown. */
export type GivenSecret = string | ({ project: string } & ({ value: string; keep: string } | { entry: string }));

/** A card of a conversation, or the agent it is with. */
export type SecretTarget = { seq: number } | { agentId: string };

/** The kept values of an agent's project; `undefined` where none can be. */
export type KeptChoices = TeamOutcome<{ project: string; values: readonly KeptValue[] }> | undefined;

/** The login and project checked when opening a server form. */
export interface ServerProject {
	computer: string;
	project: string;
	kept?: KeptChoices;
}

export interface SecretOffer {
	server?: ServerProject;
	agent: string;
	clock?: { nowMs: number; received: number };
	give(label: string, secret: GivenSecret, deadlineMs?: number): Promise<TeamOutcome>;
}

export type SecretSupport = TeamSecretActions["release"] | "sendFirst" | "until" | "sendFirstUntil";

export function supportsSecretUntil(support?: SecretSupport) {
	return support === "until" || support === "sendFirstUntil";
}

export interface SentSecret {
	/** A server offer is taken back on the connection it was read from. */
	takeBack?: () => Promise<TeamOutcome>;
	phoneName?: string;
	label: string;
	command?: string;
	history?: { uses: readonly { atMs: number; command: string }[]; earlier: number };
	held: TeamHeldSecret | "none";
}

/** The person's part in a value an agent's command asks for (#2843), on
 * this computer's backend, which holds it. */
export interface TeamSecretActions {
	release: "once" | "onSuccess";
	/** Check the exact direct conversation before showing either input. */
	offer?(conversation: ConversationKey, agentId: string): Promise<TeamOutcome<SecretOffer>>;
	check?(conversation: ConversationKey, seq: number): Promise<TeamOutcome<{ nowMs?: number }>>;
	told?(conversation: ConversationKey, seq: number): void;
	/** What is kept for the project of the agent asked about. Absent while the
	 * backend can't take a kept value back. */
	kept?(conversation: ConversationKey, target: SecretTarget): Promise<KeptChoices>;
	sent?(conversation: ConversationKey, seq: number): Promise<SentSecret | undefined>;
	/** Gives the value once: the backend holds it, and it says on the card
	 * that it was given, never the value. */
	give(conversation: ConversationKey, seq: number, secret: GivenSecret, deadlineMs?: number): Promise<TeamOutcome>;
	/** Drops a value the command has not used. */
	takeBack(conversation: ConversationKey, seq: number): Promise<TeamOutcome>;
	/** What the backend holds of the conversation's cards; undefined when it
	 * could not say. */
	held(conversation: ConversationKey, seq: number): Promise<readonly TeamHeldSecret[] | undefined>;
}

/** What an agent's message asks the person, and where that stands. The host
 * keeps the state, so every client shows the same one. */
export interface TeamAsk {
	/** The choices or fields. Absent for a question asked in words only. */
	response?: TeamAskResponse;
	/** `passed`: no answer came in time. `unknown`: a state this build has no
	 * word for. */
	state: "open" | "answered" | "withdrawn" | "passed" | "unknown";
	/** The person's message that settled it. */
	settledBy?: number;
	settledAtMs?: number;
	/** What the agent goes on with when no answer came by `byMs`. */
	otherwise?: string;
	byMs?: number;
	/** It asks leave: the person gives it each time, so it is never kept as
	 * decided for its project (#2846). */
	permission?: true;
	/** The project it was asked for, as the agent's backend names it: what
	 * the person decides from its answer holds for that project. */
	project?: string;
}

/** The message this one answers: a question, or any other one before it in
 * the same conversation. */
export interface TeamAnswers {
	seq: number;
	/** What was chosen or filled in for a question; absent for an answer in
	 * words alone. */
	value?: TeamAnswerValue;
}

/** Only a hint to inspect the private card. The holder decides whether it exists. */
export function isSentSecret(message: TeamMessage): boolean {
	return !message.answers?.value && !message.ask && /^offer-[0-9a-f]{32}$/.test(message.clientId);
}

/** Whether a message asks for a password, key or code (`secret` or
 * `secretElsewhere`), whatever its state. Its card is the only place for a
 * value, so neither desktop nor phone offers Reply on it (#4837). */
export function isSecretAsk(message: Pick<TeamMessage, "ask">): boolean {
	const kind = message.ask?.response?.kind;
	return kind === "secret" || kind === "secretElsewhere";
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
	/** An actual agent recipient for these words. Older hosts omit this. */
	agentDelivery?: { previouslyTaken: boolean; retractionTaken?: boolean };
	/** A personal page's projection of the backend's existing receipts. */
	/** Work alone adds the last two for an agent that never started: the
	 * message waits for another try, or nothing is left to say of it. */
	receipt?: "sent" | "inSession" | "read" | "answered" | "waits" | "none";
	createdAtMs: number;
	editedAtMs?: number;
	deletedAtMs?: number;
	/** How many replies a top-level message has. */
	replies: number;
	/** How this app checked it: a person signed it, or it is an agent's,
	 * which only the host vouches for, or the host says it was removed (an
	 * owner's take-down), its word unverified: nothing of it is shown, no one
	 * is named, and nothing is done to it. `local` is the person's own in
	 * their personal workspace, whose host is this computer's backend and
	 * where nobody signs (#2651). Absent where nothing was checked. */
	shownAs?: "signed" | "agent" | "removed" | "local";
	reactions?: readonly TeamReaction[];
	attachments?: readonly TeamAttachment[];
	notDelivered?: readonly TeamNotDelivered[];
	/** Optional replies to offer under these words. Only an ask waits for an answer. */
	choices?: readonly string[];
	ask?: TeamAsk;
	answers?: TeamAnswers;
	/** It is a newer version of an earlier message: `first` is the oldest
	 * version, whose number every later one names. */
	replaces?: { first: number };
	/** The version sent after it, which may have been deleted since. */
	replacedBy?: number;
}

/** Someone in a conversation besides the one who asks. */
export interface TeamParty {
	principal: PrincipalId;
	/** `unknown`: a kind this build has no word for. */
	kind: "person" | "agent" | "unknown";
	/** An agent's id on its own backend. */
	agentId?: string;
	name?: string;
	/** False once the agent was removed from its backend. */
	here?: boolean;
	/** What an agent runs on, and the name its backend has for the project it
	 * works in, also of a removed one. Older backends say neither. */
	provider?: Provider;
	project?: string;
}

export interface RecentFailedStart {
	startFailedAtMs: number;
	stage: "runtime_launch" | "structured_launch" | "worktree" | "interrupted" | "folder_not_trusted" | "other";
	reason?: string;
}

/** A conversation as a list shows it, by its newest message. */
export interface TeamRecentConversation {
	/** Ephemeral, only on a recent direct message. Null when its receipt was unreadable. */
	failedStart?: RecentFailedStart | null;
	conversation: ConversationId;
	kind: TeamConversation["kind"];
	with: readonly TeamParty[];
	/** The person took back or deleted all they wrote since its agent's last
	 * answer, and none of it is still on its way to the agent. */
	messagesWithdrawn?: true;
	/** Its agent has all the person wrote since its last answer, besides what
	 * they took back. Older backends don't say. */
	messagesReceived?: true;
	/** Nobody knows whether its agent has something the person wrote since it
	 * last wrote, and did not take back (#4301). Neither of the two above is
	 * said then. Older backends don't say. */
	messagesUnconfirmed?: true;
	newest: {
		seq: number;
		atMs: number;
		author: PrincipalId;
		/** The beginning of it. */
		text: string;
		/** How many files it carries. */
		files: number;
	};
	unread: number;
	lastReadSeq: number;
	/** How many questions in it wait for an answer, where the host counts
	 * them. */
	asking?: number;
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

/** Quiet interim progress for an unanswered direct conversation (#3568). */
export interface TeamConversationProgress {
	readonly summary?: string;
	readonly updatedAtMs?: number;
	readonly activityAtMs?: number;
}

/** Everything the Channels view shows to one person. Whatever is keyed by
 * an id the host chose is a Map, so no id reaches a built-in property the
 * way `constructor` would on a plain object. */
export interface TeamChannelsSnapshot {
	viewer: PrincipalId;
	/** The person's own organization first. */
	organizations: readonly TeamOrganization[];
	/** Who belongs to each organization: whom a direct conversation can
	 * be started with there. */
	organizationMembers: ReadonlyMap<OrganizationId, readonly PrincipalId[]>;
	/** The people and agents of the workspace shown, the viewer's: a person's
	 * id, too, names them only there. */
	directory: ReadonlyMap<PrincipalId, TeamPrincipal>;
	conversations: ReadonlyMap<OrganizationId, readonly TeamListedConversation[]>;
	members: ReadonlyMap<ConversationKey, readonly PrincipalId[]>;
	/** Conversations with more members than `members` lists: the host
	 * lists them a page at a time. */
	moreMembers?: ReadonlySet<ConversationKey>;
	/** Top-level messages and replies, in sequence order. */
	messages: ReadonlyMap<ConversationKey, readonly TeamMessage[]>;
	/** Quiet interim progress for unanswered direct conversations (#3568). */
	progress?: ReadonlyMap<ConversationKey, TeamConversationProgress>;
	/** Conversations with messages before the first one held: the host
	 * gives them a page at a time (`showEarlier`). */
	earlier?: ReadonlySet<ConversationKey>;
	/** Where messages are missing that could not be checked: at a
	 * conversation's top level, and in each of its threads. */
	missing?: ReadonlyMap<ConversationKey, readonly TeamMissingMessages[]>;
	milestones: ReadonlyMap<ConversationKey, readonly TeamMilestone[]>;
	/** The person's changes the host has not answered, by conversation:
	 * each is sent again exactly as it went, never discarded. */
	unsent?: ReadonlyMap<ConversationKey, readonly TeamUnsent[]>;
	/** The person's changes the host refused after they were kept. */
	refused?: ReadonlyMap<ConversationKey, readonly TeamRefusedChange[]>;
}

/** Messages that could not be checked, and so are not shown. */
export interface TeamMissingMessages {
	/** The thread's root; none at the conversation's top level. */
	thread?: number;
	/** The newest one's number: where the view says that some are missing. */
	seq: number;
}

/** A change the person made that the host has not answered yet. */
export interface TeamUnsent {
	change: "post" | "edit" | "delete";
	/** The client id of the message it is a change to (a post's own). */
	message: string;
	/** A post's thread. */
	thread?: number;
	/** A post's or edit's body. */
	body?: string;
	/** Whom a post mentions. */
	mentions?: readonly PrincipalId[];
	/** The message a post answers, and the files it carries. */
	answers?: TeamAnswers;
	attachments?: readonly TeamAttachment[];
}

/** A change that did not go out: the host refused it, or did not confirm an
 * answer to an agent in time. Its words stay here until the person takes them
 * back or closes it. */
export interface TeamRefusedChange extends TeamUnsent {
	/** This refusal: one message can have several. */
	id: string;
	notice: TeamNotice;
}

/** A file the composer holds until the message is posted. */
export interface TeamDraftFile {
	fileName: string;
	mediaType: string;
	bytes: number;
	/** The person's file as it was read in when picked, pasted or dropped,
	 * base64: a copy, so it still goes once the system removed its own (a
	 * file pasted from another device). In memory only, as the draft is. */
	dataB64?: string;
	/** Sent already, with a message that did not go out: it goes again as
	 * it is. */
	sent?: TeamAttachment;
}

/** A post as the composer hands it over: the text, the principals chosen in
 * the composer as mentions, and the files. */
interface TeamDraft {
	body: string;
	mentions: readonly PrincipalId[];
	files: readonly TeamDraftFile[];
	/** The message it replies to, by its number. */
	answers?: number;
}

/** What the host says about a request: a refusal (`denied`,
 * `invalid_body.too_long`, ...) or a limit name, and when it ends. The
 * notice table says each in words. */
export interface TeamNotice {
	reason: string;
	/** An already translated sign-in or CLI preflight failure on this device. */
	startDetail?: string;
	/** The backend profile the app tried to reach for a workspace request. */
	profile?: string;
	/** Where to check the original post when its submission is unconfirmed. */
	card?: { conversation: ConversationKey; seq: number };
	untilMs?: number;
	/** For a host too busy: how long it asked to be left before the next
	 * try. The device client's own "busy" says none. */
	retryAfterMs?: number;
	/** For a bound: how many it counts, such as the changes not sent yet. */
	count?: number;
}

/** How the host answered a request: taken, perhaps with something to say
 * (a post that went out while a limit kept agents from getting it), or
 * refused with its reason. A source answers every request with one and
 * never rejects: a host it cannot reach is a refusal too. */
export type TeamOutcome<Taken extends object = object> =
	| ({ taken: true; notice?: TeamNotice } & Taken)
	| { taken: false; notice: TeamNotice };

/** What a change tells beside that it was taken: the conversation it
 * opened or whom a post did not reach. */
export interface TeamChangeTaken {
	conversation?: ConversationId;
	notDelivered?: readonly TeamNotDelivered[];
}

/** A new channel as the core's `CreateChannel` command takes it. The
 * client id makes a retry name the same channel. */
interface TeamChannelDraft {
	name: string;
	visibility: TeamConversation["visibility"];
	clientId: string;
}

/** What the view asks of whoever holds the organization: the fixture now,
 * the backend's team contract once it is wired. */
export interface ServerCard {
	conversation: string;
	message: string;
	seq: number;
	agent: string;
	label: string;
	name: string;
	command: string;
	folder: string;
}

export type ServerAction = { inspect: Record<string, never> } | { takeBack: Record<string, never> }
	| { give: { value: GivenSecret; submissionId: string; latestStartMs: number } };

export interface ServerPreview {
	server?: ServerProject;
	notice?: TeamNotice;
	nowMs: number;
	binding: string;
	ready: boolean;
	held?: TeamHeldSecret;
}

export type ServerOnce = (card: ServerCard, action: ServerAction, binding?: string) => Promise<ServerPreview>;

export interface TeamChannelsActions {
	/** The view shows this conversation, or one thread of it: a source that
	 * reads from a host reads it now and keeps it current until the returned
	 * cleanup runs. */
	show(conversation: ConversationKey, threadRoot?: number): (() => void) | undefined;
	/** Reads the displayed page again while a delivery wait line is visible. */
	refreshMessages?(conversation: ConversationKey, threadRoot?: number): Promise<unknown>;
	/** Lists more of the conversation's members, while `moreMembers` says
	 * the host has more. */
	showMoreMembers(conversation: ConversationKey): Promise<TeamOutcome>;
	/** Reads the page of messages before the first one held, while
	 * `earlier` says the host has one: `came` says whether any did. */
	showEarlier(conversation: ConversationKey): Promise<TeamOutcome<{ came: boolean }>>;
	post(
		conversation: ConversationKey,
		draft: TeamDraft,
		threadRoot?: number,
	): Promise<TeamOutcome>;
	/** Sends one's own message `seq`, which `agent` never got or may not
	 * have, again to that agent alone as a message of its own, files
	 * included. Asked twice, it goes once. */
	sendAgain?(conversation: ConversationKey, seq: number, agent: PrincipalId): Promise<TeamOutcome>;
	edit(conversation: ConversationKey, seq: number, body: string): Promise<TeamOutcome>;
	remove(conversation: ConversationKey, seq: number): Promise<TeamOutcome>;
	react(
		conversation: ConversationKey,
		seq: number,
		emoji: string,
		on: boolean,
	): Promise<TeamOutcome>;
	/** Answers the question of message `seq` with what was chosen or filled
	 * in, as one of the person's messages. */
	answer(conversation: ConversationKey, seq: number, value: TeamAnswerGiven): Promise<TeamOutcome>;
	/** A value for an agent's command (#2843): only in the Work screen, for
	 * this computer's backend while it says it holds such values. Without
	 * it, a secret card shows its words and where to give it. */
	secrets?: TeamSecretActions;
	/** Only desktop Work can ask the server directly for a checked preview. */
	serverOnce?: { profile: string; exchange: ServerOnce; offers?: Pick<TeamSecretActions, "offer" | "sent"> };
	/** Whether this server lists a directly paired phone allowed to answer. */
	watchAnsweringPhone?(tell: (allowed: boolean) => void): () => void;
	markRead(conversation: ConversationKey, seq: number): Promise<TeamOutcome>;
	/** Takes someone else's message down, as an owner, once the person
	 * confirmed it at the system's prompt. */
	takeDown(conversation: ConversationKey, seq: number): Promise<TeamOutcome>;
	/** The bytes of one attachment of message `seq`, for an inline image.
	 * Rejects when they cannot be read; the thumbnail says so. */
	readAttachment(
		conversation: ConversationKey,
		attachment: TeamAttachment,
		seq: number,
	): Promise<{ mime: string; dataB64: string }>;
	/** At most the first `limit` bytes of one attachment of message `seq`,
	 * for a text file's preview; `whole` when they are all of it. Rejects
	 * when they cannot be read; the file keeps its chip then. */
	readAttachmentHead(
		conversation: ConversationKey,
		attachment: TeamAttachment,
		seq: number,
		limit: number,
	): Promise<{ bytes: Uint8Array; whole: boolean }>;
	/** A selected video in Work. The player owns the stream until it closes. */
	streamVideo?(conversation: ConversationKey, attachment: TeamAttachment, seq: number): Promise<AttachmentStream>;
	/** Puts one attachment of message `seq` in front of the person. Rejects
	 * when it can't; its chip says so. */
	openAttachment(conversation: ConversationKey, attachment: TeamAttachment, seq: number, target?: "default"): Promise<void>;
	createChannel(
		organization: OrganizationId,
		channel: TeamChannelDraft,
	): Promise<TeamOutcome<{ conversation: ConversationKey }>>;
	/** The direct conversation with `principal`, opened if there is none. */
	openDirectMessage(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<TeamOutcome<{ conversation: ConversationKey }>>;
	/** Sends the person's change to `message` (its client id) in
	 * `conversation` again, exactly as it went. */
	tryAgain(conversation: ConversationKey, message: string): Promise<TeamOutcome>;
	/** Sends every change the person made in `organization` that the host has
	 * not answered again, in order. */
	tryAllAgain(organization: OrganizationId): Promise<TeamOutcome>;
	/** Closes the refusal `id`: the person took its words back, or needs them
	 * no more. */
	closeRefused(conversation: ConversationKey, id: string): void;
	/** Resets this app's record of what it checked in `organization`, which
	 * no longer holds: what it remembered goes, and it checks everything
	 * again. Changes not sent yet stay. */
	resetMemory(organization: OrganizationId): Promise<TeamOutcome>;
	/** Signs again the person's own changes the host lost when it went back
	 * to an older copy, under the system's prompt for each batch (#1402).
	 * `moved`: the host's log changed meanwhile; what is left is read again. */
	signAgain(organization: OrganizationId): Promise<TeamOutcome<TeamSignedAgain>>;
	/** Opens the composer of a conversation whose host tells of it as
	 * another place (`placeNotice`), in this window, until the host tells of
	 * it as something else again. */
	writeAnyway(conversation: ConversationKey): void;
}

export interface TeamChannelsSource {
	snapshot: TeamChannelsSnapshot;
	actions: TeamChannelsActions;
}

/** Whether the people were read: they always name the viewer. Until then a
 * name that is not held is on its way; after it, the people don't say it. */
export function peopleRead(snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">): boolean {
	return snapshot.directory.has(snapshot.viewer);
}

/** Who a sender nobody names is, as far as its place says: the viewer
 * themself; an agent, where the host vouches for its message or only agents
 * write besides the person; else someone. */
export type UnnamedSender = "you" | "agent" | "someone";

/** Who wrote `message`, for when nobody names them. */
export function unnamedAuthor(
	message: Pick<TeamMessage, "author" | "shownAs">,
	viewer: PrincipalId,
	organization: { personal?: boolean } | undefined,
): UnnamedSender {
	if (message.author === viewer) return "you";
	return message.shownAs === "agent" || organization?.personal ? "agent" : "someone";
}

/** The name of `id`; none until the people who say it are read, and never
 * the id itself. A row shows `TeamName` then, a sentence `nameInWords`. */
export function principalName(
	directory: TeamChannelsSnapshot["directory"],
	id: PrincipalId,
): string | undefined {
	return directory.get(id)?.name;
}

/** The conversation's title as a person reads it: a channel's name, or the
 * other party of a direct conversation, once their name is known. */
export function conversationTitle(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	conversation: TeamConversation,
): string | undefined {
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
	return other === undefined ? undefined : snapshot.directory.get(other);
}

/** Only the agent's last message may offer replies, and only at the end
 * of the whole conversation. The page and the listing can disagree. */
export function suggestedReplyMessage(
	messages: readonly TeamMessage[] | undefined,
	agent: PrincipalId,
	lastSeq: number,
) {
	const last = messages?.[messages.length - 1];
	if (!last?.choices || last.ask || last.deletedAtMs !== undefined || last.shownAs === "removed") return undefined;
	if (last.threadRoot !== undefined || last.seq !== lastSeq || last.author !== agent) return undefined;
	return { seq: last.seq, choices: last.choices };
}
