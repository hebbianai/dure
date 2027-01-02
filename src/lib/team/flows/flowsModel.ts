// What the workspace flows read and ask (#1434, contract D0 revision 3,
// sections 5 to 7): create a workspace this computer hosts, invite someone
// with a one-use link, join from such a link, and admit whoever joined.
//
// The keys, the link's parse, the 6-digit code, the OS presence prompt and
// every signature belong to the app's Rust side (lane K2, with K3's
// prompt). This is what that side reports to a window and what a window
// may ask of it. A window shows nothing it was not given here, and it never
// computes, compares or keeps a code: the owner sees hers only in the OS
// prompt (5.4).
//
// Every request is answered with a `TeamOutcome`, as the Channels view's
// are. A refusal's reason is the host's code (section 11) or one of the
// app's own below, and `teamNotices.ts` says each in words:
// - presence: `presence.cancelled`, `presence.failed`,
//   `presence.unavailable`, `presence.unbound` (the OS did not approve, or
//   this build's keys cannot manage, section 7);
// - a pasted link: `link.malformed`, `link.newer` (a scheme this build does
//   not know), `link.held` (an organization this app already holds, 2.2),
//   `link.spent` (this app ran a join with it already, 5.2),
//   `link.expired` (its hint says so);
// - a running join: `join.mismatch` (frame 2 does not match the link),
//   `join.silent` (the host was silent three times, 9.4), `join.cancelled`;
// - a display name: `display_name.digits` (four or more digits, which could
//   be read as a code, 4.7 rule 1), `display_name.long`;
// - hosting: `hosting.backend`, `hosting.update`, `hosting.platform`;
// - membership: the host's `invalid_entry.<rule>` (`last_owner`, `self`, ...).
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamOutcome,
	TeamRole,
} from "@/lib/team/teamModel";

export type TeamInviteRole = TeamRole;

/** A phone paired with this computer's hub, from the hub's own device list.
 * Paired phones reach the workspace this computer hosts as its owner, so
 * creating one lists them; removing one stays Settings → Mobile's. */
export interface TeamPairedPhone {
	id: string;
	label: string;
}

/** Whether this computer can host a workspace: its backend runs the phone
 * hub and speaks `team_host.v1` (section 6). */
type TeamHosting =
	| { available: true; phones: readonly TeamPairedPhone[] }
	| { available: false; reason: string };

/** An invite this app made that nobody has used yet. */
export interface TeamOpenInvite {
	/** The invite's public key: what cancelling it names (4.5). */
	key: string;
	role: TeamInviteRole;
	conversations: readonly ConversationId[];
	expiresAtMs: number;
}

/** Someone who joined with an invite this app made and waits to be
 * admitted (4.7, 5.3). Only the owner who made the invite sees it. */
export interface TeamWaitingJoin {
	principal: PrincipalId;
	/** As the joiner chose it: show it quoted, never as this app's words. */
	displayName: string;
	/** The host's choice, unique in the organization. */
	handle: string;
	role: TeamInviteRole;
	/** `answered`: this app answered the join and waits for the joiner's
	 * random. `ready`: that random opened the recorded commitment, so the
	 * code exists and the person can admit or refuse. */
	stage: "answered" | "ready";
	/** People already in whose display name reads the same after Unicode
	 * normalization, case folding and look-alike characters (4.7 rule 2). */
	looksLike: readonly { name: string; handle: string }[];
	/** When the invite ends; a join still waiting then is forgotten. */
	expiresAtMs: number;
	/** The code, given only where no OS prompt can show it: a device whose
	 * keys are a plain file in a disposable test root (5.4). Never set
	 * anywhere else, so the window never shows an owner's code. */
	testCode?: string;
}

/** Where a join this app runs from a link stands (5.2 to 5.5). */
export type TeamJoinProgress =
	/** Dialing the host and running the three frames. */
	| { stage: "joining" }
	/** The host holds the request; the inviter's app has not answered. */
	| { stage: "waiting" }
	/** The number to read out. `admitted`: the host says active and this app
	 * verified its own certificate in the log (condition 1 of 5.5).
	 * `matched`: the person said the inviter heard this number (condition 2).
	 * The workspace is joined once both hold. */
	| { stage: "code"; code: string; admitted: boolean; matched: boolean }
	| { stage: "joined"; organization: OrganizationId }
	/** It ended without joining. Nothing more is tried with that link. */
	| { stage: "ended"; reason: string };

export interface TeamJoin {
	/** The app's own name for the join: one per link, never the host's. */
	id: string;
	/** Both names are the link's hints. */
	organizationName: string;
	inviterName: string;
	displayName: string;
	progress: TeamJoinProgress;
}

/** What a pasted link says, read before any key is made or any host
 * dialed. Every field is a hint: the invite the host proves is what counts. */
export interface TeamLinkPreview {
	organizationName: string;
	inviterName: string;
	expiresAtMs: number;
}

/** Someone in a workspace, as the membership log this app verified says
 * (4.1): never the host's word alone. */
export interface TeamMember {
	principal: PrincipalId;
	/** As they chose it: show it as a name or quoted. */
	displayName: string;
	handle: string;
	role: TeamInviteRole;
	/** This app's own person there. */
	you: boolean;
}

/** A workspace this app holds keys for: one it created or joined. */
export interface TeamWorkspace {
	id: OrganizationId;
	name: string;
	/** This person's role there. */
	role: TeamInviteRole;
	/** Whether this app can sign management there: its keys are bound to it
	 * (`os_bound`) or a test file (section 7). On any other keystore it reads
	 * and posts only, owner or not. */
	manages: boolean;
	members: readonly TeamMember[];
	/** This device can't manage it any more, and why: it may be forgotten
	 * here. */
	stranded?: TeamStranded;
}

/** Why this device can't manage a workspace any more: it founded it at a
 * server this computer no longer runs, or its host has not answered since
 * `sinceMs` (a week or more). */
export type TeamStranded = { because: "hosted_elsewhere" } | { because: "silent"; sinceMs: number };

/** A workspace this computer's backend hosts, as `team_list` answers
 * (section 6). Freezing and deleting one needs no key: they only take away. */
export interface TeamHostedWorkspace {
	id: OrganizationId;
	name: string;
	/** The host restricts this workspace to one guest and one private channel. */
	agentQuestions?: true;
	/** `unavailable`: the hub can't open it now. It can still be deleted. */
	state: "active" | "frozen" | "unavailable";
	/** This app created it. One it did not is shown as such, since another
	 * program of this user could have made it. */
	created: boolean;
}

export interface TeamFlowsSnapshot {
	hosting: TeamHosting;
	invites: ReadonlyMap<OrganizationId, readonly TeamOpenInvite[]>;
	waiting: ReadonlyMap<OrganizationId, readonly TeamWaitingJoin[]>;
	/** This app's own joins, newest last, until each is taken off. */
	joins: readonly TeamJoin[];
	workspaces: readonly TeamWorkspace[];
	/** Empty where this computer hosts none, or cannot say. */
	hosted: readonly TeamHostedWorkspace[];
	/** False until the hub's list was read: `hosted` then says nothing. */
	hostedRead?: boolean;
	/** The device listed this app's workspaces: until then, none is known to
	 * be missing. A fixture's are always listed. */
	ready?: boolean;
}

export interface TeamCreateDraft {
	name: string;
	/** Work founds a workspace for one guest and one private channel. */
	agentQuestions?: true;
	/** How the creator is shown to the people who join. */
	displayName: string;
	/** Kept while the form is open, so sending again names the same
	 * organization (section 6). */
	clientId: string;
}

interface TeamInviteDraft {
	role: TeamInviteRole;
	conversations: readonly ConversationId[];
}

/** Every management request (create, invite, cancel, admit, refuse) asks
 * the OS for the person's presence first; its reason says what it is for.
 * Every request answers: once the person answers the prompt, a host that
 * does not answer within the carrier's deadlines (9.4) is `unavailable`. A
 * create and a new invite keep their dialog open until then. */
export interface TeamFlowsActions {
	create(
		draft: TeamCreateDraft,
	): Promise<TeamOutcome<{ organization: OrganizationId }>>;
	/** The link is the invite: the app keeps no copy of it once shown. */
	invite(
		organization: OrganizationId,
		draft: TeamInviteDraft,
	): Promise<TeamOutcome<{ link: string; expiresAtMs: number }>>;
	cancelInvite(organization: OrganizationId, key: string): Promise<TeamOutcome>;
	/** Admits a ready join. The OS prompt begins with the code, the one
	 * place the owner sees it. `leftOut` are the invite's channels the host
	 * no longer let them into. */
	admit(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<TeamOutcome<{ leftOut: readonly ConversationId[] }>>;
	refuse(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<TeamOutcome>;
	readLink(link: string): Promise<TeamOutcome<{ invite: TeamLinkPreview }>>;
	/** Starts the one join a link allows. A failure before the host took
	 * anything may be tried again; after that the join only ends. */
	join(
		link: string,
		displayName: string,
	): Promise<TeamOutcome<{ join: string }>>;
	/** The person says the inviter heard the same number. Where the keys are
	 * bound to this app, the OS asks again, quoting it. */
	confirmMatch(join: string): Promise<TeamOutcome>;
	/** Gives a join up and drops the keys made for it. */
	cancelJoin(join: string): Promise<TeamOutcome>;
	/** Takes a joined or ended join off the list. */
	dismissJoin(join: string): void;
	/** An owner removes someone else: their streams close and their app drops
	 * its keys and data for the workspace (4.3, 11). */
	removeMember(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<TeamOutcome>;
	/** This person leaves; once the host takes it, this app drops its keys and
	 * data for the workspace. */
	leave(organization: OrganizationId): Promise<TeamOutcome>;
	/** On the host computer, without a key. */
	freeze(organization: OrganizationId): Promise<TeamOutcome>;
	/** Gives back, so it needs an owner's presence (section 6). */
	unfreeze(organization: OrganizationId): Promise<TeamOutcome>;
	/** On the host computer, without a key: the workspace and its history
	 * are gone for everyone. */
	deleteHosted(organization: OrganizationId): Promise<TeamOutcome>;
	/** Forgets a workspace this device can't manage any more, here only:
	 * it may still exist for the others in it. */
	forget(organization: OrganizationId): Promise<TeamOutcome>;
	/** Reads again what this computer's hub says: the workspaces it hosts,
	 * the phones, and which workspaces may be forgotten here now. */
	readHosting(): Promise<void>;
}

export interface TeamFlowsSource {
	snapshot: TeamFlowsSnapshot;
	actions: TeamFlowsActions;
	/** Reads who waits under this person's invites in `organization` again
	 * and again, while a screen shows them; the returned function stops it.
	 * A source with no host to ask has none. */
	followWaiting?(organization: OrganizationId): () => void;
}
