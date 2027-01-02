import type { TurnFailureRecord } from "@/lib/agents/chat/turnFailureRecord";
import type { AgentNow } from "@/lib/work/agentNow";
import type { HeavyTurnWait } from "@/lib/work/heavyTurnWait";
import type { SessionUnfinished } from "@/lib/work/unfinishedCopy";
import type { RecoveryFault, RecoveryHold } from "@/lib/agents/accountRecoveryContract";
import type { PendingApproval } from "@/lib/agents/approvalRequest";
import type { AgentResultRead } from "@/lib/agents/agentReadMarks";
import type { PendingQuestion } from "@/lib/agents/questionRequest";
import { type AgentHostWait, waitsInTerminal } from "@/lib/agents/inputReason";
import {
	HUB_AGENT_SETTING_KINDS,
	type HubAgentSettingKind,
	type HubModelChangeWait,
	type HubModelOffer,
} from "@/lib/hub/agentSettingWire";
import {
	type CatalogDisplayState,
	catalogDisplayState,
} from "@/lib/hub/catalogDisplayState";
import type { SpaceRowDetail } from "@/lib/spaces/spaceRowDetail";
import type { SpacesFacetSource } from "@/lib/spaces/spacesViewProjection";

/** The catalog's account line. Mirrors `SessionAccountSummary` in the hub
 * protocol; the phone reads this type too, so it stays free of desktop state. */
export interface SessionAccountSummary {
	/** Absent: the provider's default account, which the phone names itself. */
	readonly label?: string;
	/** A switch queued behind the running turn. */
	readonly pending?: { readonly label?: string };
}

/** A live working turn. No start when Work cannot date it. */
export interface WorkingTurn {
	readonly workingSinceMs?: number;
	readonly compactingSinceMs?: number;
	readonly quietSinceMs?: number;
	readonly progressUnconfirmed?: true;
	readonly programReport?: string;
	readonly heavyTurnWait?: HeavyTurnWait;
}

/** Desktop-owned row presentation carried by the live catalog, never the
 * phone's durable placement cache. Missing observations stay missing. */
export interface SessionPresentation
	extends Omit<
			SpacesFacetSource,
			"desktopId" | "desktopName" | "branch" | "displayState"
		>,
		CatalogDisplayState,
		WorkingTurn {
	readonly pinned?: boolean;
	readonly pinOrder?: number;
	readonly detail?: string;
	/** Where `detail` came from (`spaceRowDetail.ts`), so the phone sets a
	 * path in mono and a message in its UI font. A word on the wire; absent
	 * without a detail and from older desktops. */
	readonly detailSource?: string;
	/** Present only when the phone may read and switch this session's account. */
	readonly account?: SessionAccountSummary;
	/** The phone may let the agent go on with another provider (#2857): this
	 * window answers it and the agent's backend can keep such a move. */
	readonly providerMove?: true;
	/** The approval the agent waits on, while the Host carries what its
	 * provider asks (`pendingApproval`): the wait `displayState: "blocked"`
	 * names, with the attention id an answer quotes. */
	readonly approval?: PendingApproval;
	/** The question the agent waits on, while the Host carries what its
	 * provider asks (`pendingQuestion`). A phone's alert about it says its
	 * first line. Absent from older desktops, and where the list would carry
	 * too much question text. */
	readonly question?: PendingQuestion;
	/** The person muted this agent's notifications, here or from the phone
	 * (`agentNotificationMute.ts`). The phone sends no local alert for it;
	 * the desktop already sends it no push. Absent means not muted. */
	readonly notificationsMuted?: boolean;
	/** A person gave the row's title on this desktop (`agentNameGiven.ts`):
	 * the flag alone, never the text. A phone keeps it over the name a full
	 * Host's own hub knows the same agent by. Absent for a made-up title and
	 * from older desktops. */
	readonly titleGiven?: true;
	/** The Agent the row shows. The phone keys who manages whom by it, so it
	 * never rebuilds this desktop's row keys. Absent for a row that is no
	 * Agent. */
	readonly agentId?: string;
	/** The setting kinds the phone may change on that Agent
	 * (`agentSettingWire.ts`): each one whose value this desktop knows for
	 * it. Words, since a phone may meet a newer desktop's kind; absent for a
	 * row that is no Agent and from older desktops. */
	readonly agentSettings?: readonly string[];
	/** Its display manager when that is an Agent, from the one relation owner
	 * (`agentRelations.ts`). Absent when no fact names one: the phone then
	 * lists the agent at the top level. */
	readonly managerAgentId?: string;
	/** Its display manager when that is a plain shell row, by the Hmux
	 * Session the phone keys that row by. At most one of the two is set. */
	readonly managerSessionId?: string;
	/** When the Agent's backend continues it by itself after its usage limit
	 * resets or a passing fault, while recovery waits for that: the backend's
	 * own wait (`agent_recovery.waits`), not a row's words. The phone reads it
	 * with the shared needs-person and row rules, as the desktop does. Absent
	 * while no wait is known. */
	readonly continuesAtMs?: number;
	/** Only beside a failed turn. An older computer leaves this out. */
	readonly turnFailure?: TurnFailureRecord;
	/** Beside a wait to go on by itself after a passing fault (#4529), and why
	 * the turn was cut off, where that is known. Without `continuesAtMs` it
	 * waits for the provider to answer. A word on the wire; absent otherwise
	 * and from older computers. */
	readonly recoveryFault?: {
		readonly cause?: string;
		/** The wait, where the phone may settle it. Only the agent's own backend
		 * says so to the phone, never this app. */
		readonly attemptId?: string;
	};
	/** When the usage limit that stopped the Agent resets, beside
	 * `displayState: "error"`: a terminal Agent's, while nothing continues it by
	 * itself and it stands at the very episode its backend lists
	 * (`matchedLimitResetMs`), a failed turn or Claude's own limit dialog
	 * (#4708), or a Chat Agent's (`chatLimitsReached`, #4588). Shown on the
	 * phone only while in the future. Absent otherwise; an older desktop sends
	 * the dialog as `input` with `terminalDialog`. */
	readonly limitResetsAtMs?: number;
	/** The model of another group that has room on the same login, for an Agent
	 * that stands on its model group's limit (#4621). The phone draws it and
	 * sends it back; this desktop chooses it. Absent while there is none and
	 * from older desktops. */
	readonly goOnWithModel?: HubModelOffer;
	/** Instead of `goOnWithModel`: the Agent's change to such a model waits, and
	 * for what (#4621). A field of its own, as a phone from before it draws
	 * every offer as a button. */
	readonly modelChangeWaits?: HubModelChangeWait;
	/** The Agent changed to such a model and the message to go on didn't reach
	 * it, until it works again (#4621). */
	readonly goOnUntold?: true;
	/** Since when the Agent rests (`agent_runtime.resting.list`, #3928): its
	 * backend stopped it while it was idle, and a message wakes it. Its
	 * `displayState` still says what its session does. Absent for one that
	 * ended or runs and from older desktops. */
	readonly restingSinceMs?: number;
	/** The newest direct message, in Unix milliseconds, whose turn Work confirmed.
	 * Without a conversation, since when the agent was quiet (`quietSince`):
	 * the earlier of its `activityAt` and `restingSinceMs`.
	 * Work must be open after 24 hours to confirm it, and a desktop restart clears all confirmations. */
	readonly settledAtMs?: number;
	/** Where Work read that the last turn was stopped before it was done,
	 * instead of `settledAtMs`: the row stays for a week of rest and says so.
	 * Not when it was stopped, but the time `settledAtMs` would have: the
	 * newest direct message, or since when the agent was quiet. Absent
	 * otherwise and from older desktops. */
	readonly stoppedAtMs?: number;
	/** The computer's backend doesn't know how the last turn of this agent in a
	 * cloud ended (`observedCloudTurnUnconfirmed`, #4607): the hub says it, not
	 * this desktop's sidebar. Absent once the turn is settled, for an agent
	 * that isn't in a cloud and from older computers. */
	readonly cloudTurnUnconfirmed?: true;
	/** The Agent's open approval or question is still its lead's to answer
	 * (`leadAnswersUntil`, #4149): the person isn't needed yet. Its
	 * `displayState` still says the request. Absent otherwise and from older
	 * desktops. */
	readonly waitsForLead?: true;
	/** Why recovery keeps that waiting Agent on its own account instead of
	 * moving it, beside `continuesAtMs`. A word on the wire: a phone reads
	 * one a newer desktop adds as a plain wait (`isRecoveryHold`). */
	readonly heldReason?: RecoveryHold;
	/** The name of the account the held Agent waits for; absent for the
	 * provider's default account, which the phone names itself. */
	readonly heldAccount?: string;
	/** Recovery keeps the Agent on its account at its next limit: a person
	 * pinned it, here, from the phone or with the CLI, or its account is not
	 * allowed for recovery. Turning the phone's switch off then lets recovery
	 * move it. Known only where `agentSettings` lists `recovery_pinned`;
	 * absent means recovery may move it. */
	readonly recoveryPinned?: true;
	/** Dure follows this agent's pull request for failed checks and review
	 * feedback (#3272). Known only where `agentSettings` lists
	 * `follow_pull_request`; absent means not following. */
	readonly followPullRequest?: true;
	/** The agent's own computer picks one pull request for its row menu.
	 * A newer computer may report a state this phone does not know. */
	readonly pullRequest?: {
		readonly number: number;
		readonly url: string;
		readonly state: string;
		readonly checksFailed: boolean;
	};
	/** The Agent reads connecting because its backend's recovery is moving
	 * its expired sign-in to another account, as the desktop's attention
	 * watcher resolved it. The phone's rows say so with the shared row rule.
	 * Absent otherwise and from older desktops. */
	readonly switchingAccount?: true;
	/** The agent waits on a dialog its program shows in its terminal, which
	 * its provider never asked about (the Host's `input_required` with the
	 * reason `terminal_dialog`, `first_run_prompt` or `start_held`). It is
	 * answered in that terminal, not with a reply. Absent otherwise and from older desktops. */
	readonly terminalDialog?: true;
	/** The attention ID of the terminal’s resume menu. */
	readonly resumeChoice?: string;
	/** A hub offering both resume choices says whether it can also save
	 * the choice. Older hubs omit this and take only the summary answer. */
	readonly rememberResume?: boolean;
	/** How many messages unsent text at the agent's prompt holds, while the
	 * Host waits on the person for that (`input_required` with the reason
	 * `held_prompts`). Only the person can send or clear that text, in the
	 * terminal; a reply would be held too. Absent otherwise and from older
	 * desktops. */
	readonly heldPrompts?: number;
	/** How far the person has read the Agent's finished turns, by its
	 * backend's read mark (#2056): read here counts on the phone, whose Has a
	 * result leaves it out (`resultRead`). Absent while this desktop does not
	 * know the mark, where the backend keeps none, and from older desktops:
	 * the phone then goes by its own record. */
	readonly read?: AgentResultRead;
	/** Whether this computer accepts `RemoveAgentV1` for this row's agent.
	 * Absent from older computers; an older phone ignores it. */
	readonly removable?: boolean;
	/** Quiet summary of an agent that stopped, ended, or rested without
	 * finishing its work (#4859). Populated only by this box's hub backend,
	 * never by screen layout. */
	readonly unfinished?: SessionUnfinished;
}

/** The Agent a row shows and who manages it, as the relation owner says. */
export type SessionAgentRelation = Pick<
	SessionPresentation,
	"managerAgentId" | "managerSessionId"
> & { readonly agentId: string };

/** What a row says of the backend's wait: after a passing fault (#4529) only
 * while the agent still shows the error (`failed`), as a wait listed for one
 * that finished a turn since is over, and no time once that has passed or
 * while the provider doesn't answer. */
export function publishedWait(
	continuesAtMs: number | undefined,
	fault: RecoveryFault | undefined,
	failed: boolean,
	nowMs: number,
): { readonly continuesAtMs?: number; readonly fault?: RecoveryFault } {
	if (!fault) return { continuesAtMs };
	if (!failed) return {};
	const timed = !fault.unreached && continuesAtMs !== undefined && continuesAtMs > nowMs;
	return { fault, ...(timed ? { continuesAtMs } : {}) };
}

/** What the desktop knows of a row beyond its Spaces facets. */
type PresentationRow = SpacesFacetSource & {
	readonly providerMove?: boolean;
	readonly now?: AgentNow;
	readonly detail?: string;
	readonly detailSource?: SpaceRowDetail["source"];
	readonly pinned?: boolean;
	readonly pinOrder?: number;
	readonly approval?: PendingApproval;
	readonly question?: PendingQuestion;
	readonly notificationsMuted?: boolean;
	readonly titleGiven?: boolean;
	readonly continuesAtMs?: number;
	readonly fault?: RecoveryFault;
	readonly limitResetsAtMs?: number;
	readonly goOnWithModel?: HubModelOffer;
	readonly modelChangeWaits?: HubModelChangeWait;
	readonly goOnUntold?: boolean;
	readonly restingSinceMs?: number;
	readonly settledAtMs?: number;
	readonly stoppedAtMs?: number;
	readonly waitsForLead?: boolean;
	readonly heldReason?: RecoveryHold;
	readonly heldAccount?: string;
	/** Undefined while the Agent's backend has not listed its pins. */
	readonly recoveryPinned?: boolean;
	readonly switchingAccount?: boolean;
	readonly hostWait?: AgentHostWait;
	readonly read?: AgentResultRead;
	/** Whether this computer accepts `RemoveAgentV1` for this row's agent.
	 * Absent from older computers; an older phone ignores it. */
	readonly removable?: boolean;
};

/** Whether the phone may change each kind on the row's Agent through this
 * desktop screen. `follow_pull_request` is offered by the agent's backend phone
 * hub directly (`agent_follow_pr.rs`). */
const OFFERED_SETTINGS: {
	readonly [Kind in HubAgentSettingKind]: (row: PresentationRow) => boolean;
} = {
	recovery_pinned: (row) => row.recoveryPinned !== undefined,
	follow_pull_request: () => false,
	notifications_muted: () => true,
};

export function sessionPresentation(
	row: PresentationRow,
	account?: SessionAccountSummary,
	relation?: SessionAgentRelation,
): SessionPresentation {
	// Claude's own limit dialog travels as a turn the limit stopped, which a
	// phone already out reads too, and not as a dialog (#4708). A failed turn
	// with a reset is at its limit too, whatever its Host said of it (#4724).
	const stop = row.now?.kind === "waits" && (row.displayState === "error" || row.displayState === "limit")
		? row.now.stop : undefined;
	const cause = stop?.cause;
	const atLimitDialog = row.limitResetsAtMs !== undefined && row.hostWait?.reason === "terminal_dialog";
	const atLimit = atLimitDialog || (row.limitResetsAtMs !== undefined && row.displayState === "error");
	return {
		pinned: row.pinned,
		pinOrder: row.pinOrder,
		activityAt: row.activityAt,
		...(stop?.reason && { turnFailure: {
			reason: stop.reason,
			...(cause?.error && { error: cause.error }),
			...(cause?.status != null && { status: cause.status }),
			...(cause?.requiredRuntimeVersion && { requiredRuntimeVersion: cause.requiredRuntimeVersion }),
		} }),
		...catalogDisplayState(atLimit ? "limit" : row.displayState),
		...(row.now?.kind === "responding" && row.now.compactingSinceMs !== undefined && {
			compactingSinceMs: row.now.compactingSinceMs,
		}),
		...(row.now?.kind === "responding" && row.now.heavyTurnWait !== undefined && {
			heavyTurnWait: row.now.heavyTurnWait,
		}),
		...(row.displayState === "working" && row.now?.kind === "responding" && {
			...(row.now.sinceMs !== undefined && { workingSinceMs: row.now.sinceMs }),
			...(row.now.quietSinceMs !== undefined && { quietSinceMs: row.now.quietSinceMs }),
			...(row.now.unconfirmed && { progressUnconfirmed: row.now.unconfirmed }),
			...(row.now.reported && { programReport: row.now.reported }),
		}),
		projectId: row.projectId,
		projectName: row.projectName,
		cwd: row.cwd,
		kind: row.kind,
		hostId: row.hostId,
		hostLabel: row.hostLabel,
		provider: row.provider,
		detail: row.detail,
		...(row.detail && row.detailSource ? { detailSource: row.detailSource } : {}),
		...(account ? { account } : {}),
		...(row.providerMove ? { providerMove: true as const } : {}),
		...(row.approval ? { approval: row.approval } : {}),
		...(row.question ? { question: row.question } : {}),
		...(row.notificationsMuted ? { notificationsMuted: true } : {}),
		...(row.titleGiven ? { titleGiven: true as const } : {}),
		...(relation
			? {
					agentId: relation.agentId,
					agentSettings: HUB_AGENT_SETTING_KINDS.filter((kind) =>
						OFFERED_SETTINGS[kind](row),
					),
				}
			: {}),
		...(relation?.managerAgentId ? { managerAgentId: relation.managerAgentId } : {}),
		...(relation?.managerSessionId
			? { managerSessionId: relation.managerSessionId }
			: {}),
		...(row.continuesAtMs === undefined ? {} : { continuesAtMs: row.continuesAtMs }),
		...(row.fault ? { recoveryFault: row.fault.cause ? { cause: row.fault.cause } : {} } : {}),
		...(row.limitResetsAtMs === undefined ? {} : { limitResetsAtMs: row.limitResetsAtMs }),
		...(row.goOnWithModel ? { goOnWithModel: row.goOnWithModel } : {}),
		...(row.modelChangeWaits ? { modelChangeWaits: row.modelChangeWaits } : {}),
		...(row.goOnUntold ? { goOnUntold: true as const } : {}),
		...(row.settledAtMs === undefined ? {} : { settledAtMs: row.settledAtMs }),
		...(row.stoppedAtMs === undefined ? {} : { stoppedAtMs: row.stoppedAtMs }),
		...(row.restingSinceMs === undefined ? {} : { restingSinceMs: row.restingSinceMs }),
		...(row.waitsForLead ? { waitsForLead: true as const } : {}),
		...(row.heldReason ? { heldReason: row.heldReason } : {}),
		...(row.heldReason && row.heldAccount ? { heldAccount: row.heldAccount } : {}),
		...(row.recoveryPinned ? { recoveryPinned: true as const } : {}),
		...(row.switchingAccount ? { switchingAccount: true as const } : {}),
		// The question is a dialog in that terminal as well.
		...(waitsInTerminal(row.hostWait) && !atLimitDialog
			? { terminalDialog: true as const }
			: {}),
		...(row.hostWait?.reason === "resume_choice"
			? { resumeChoice: row.hostWait.attentionId }
			: {}),
		...(row.hostWait?.reason === "held_prompts"
			? { heldPrompts: row.hostWait.count }
			: {}),
		...(row.read ? { read: row.read } : {}),
	};
}
