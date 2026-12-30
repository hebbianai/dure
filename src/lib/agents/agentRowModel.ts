// One agent row, as every list of agents shows it: Next up today, and the
// Work view, crowded Space cards, a coordinator's team line and the phone
// home as they arrive. This module decides what a row says and in which
// order, as semantic values; each client turns them into its own copy. It
// imports no store, i18n or React, so the phone's build can share it.
import type { RecoveryFault, RecoveryHold } from "@/lib/agents/accountRecoveryContract";
import {
	type AgentDisplayState,
	isFailedDisplayState,
	recoveryAdjustedDisplayState,
	restingMarkState,
	shownAgentState,
} from "@/lib/agents/agentStateModel";
import type { AgentHostWait } from "@/lib/agents/inputReason";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import {
	type ProgramStatusNoticeKind,
	readableProgramMessage,
} from "@/lib/agents/programStatus";
import type { AgentRelationSummary } from "@/lib/agents/relations/agentRelations";
import { markdownPlainText } from "@/lib/markdown/markdownPlainText";

/** Why the row is in a list that sorts by attention, as one semantic value.
 * Messages the person's unsent text holds are a reason of their own, with
 * their count: the agent asks nothing, so the row does not say it waits for
 * input. */
export type AgentRowStatus =
	| { readonly [K in NamedRowStatus]: { readonly kind: K } }[NamedRowStatus]
	| { readonly kind: "held_prompts"; readonly count: number };

/** The reasons a row is listed that their name says in full. */
type NamedRowStatus =
	| "approval"
	| "input"
	| "sign_in"
	| "error"
	| "unexpected_exit"
	| "sign_in_exit"
	| "start_failed"
	| "folder_trust"
	| "result";

/** The agents a row's agent manages, summed over its whole subtree, as the
 * relation owner counts them. */
export type AgentRowManagedSummary = AgentRelationSummary;

/** The state the mark beside a team's summary shows: its most urgent
 * member's — someone who needs a person (the accent), then someone working.
 * A quiet team draws no mark; the words already say what it manages. */
export function agentRowManagedState(
	managed: AgentRowManagedSummary,
): AgentDisplayState | undefined {
	if (managed.needsPerson > 0) return "blocked";
	if (managed.working > 0) return "working";
	return undefined;
}

/** What a program waits on its person for in its terminal: a dialog of its
 * own, a permission, an answer or a sign-in. */
export type TerminalWaitReason =
	| "dialog"
	| "permission"
	| "question"
	| "auth"
	| "code_mode"
	| "start";

/** The row's activity. It comes only from structured facts: a pending
 * approval or question the Host projected, a program reporting that it waits
 * on its person (with its own words when they read as words) or that it
 * failed, or the last prompt from hooks or the Chat timeline. Never terminal
 * text. `app` is the name the program's report reads by. A question is its
 * first one, on one line, and how many more it asks. */
export type AgentRowActivity =
	| {
			readonly kind: "approval";
			readonly toolName: string;
			readonly summary?: string;
	  }
	| {
			readonly kind: "question";
			readonly question: string;
			readonly more: number;
	  }
	| {
			readonly kind: "terminal_wait";
			readonly reason: TerminalWaitReason;
			readonly app?: string;
			readonly message?: string;
	  }
	| {
			readonly kind: "program_failure";
			readonly app?: string;
			readonly message: string;
	  }
	| { readonly kind: "asked"; readonly text: string };

const WAIT_REASON: Readonly<
	Record<Exclude<ProgramStatusNoticeKind, "error">, TerminalWaitReason>
> = {
	blocked: "dialog",
	permission: "permission",
	question: "question",
	auth: "auth",
};

/** What the agent's backend recovery does for it by itself, as its row says
 * it: it continues the agent once its usage limit resets, or it is moving the
 * agent's expired sign-in to another account; or, when nothing continues it,
 * that its quota group's limit stopped it and when the group runs again.
 * Flat, as rows compare by field; a row says at most one. */
export interface AgentRecoveryNote {
	/** When the same account continues it after its usage limit resets. */
	readonly continuesAtMs?: number;
	/** The passing fault it waits after, when it does not wait for a limit;
	 * only beside `continuesAtMs`. */
	readonly fault?: RecoveryFault;
	/** Why recovery keeps the waiting agent on its own account instead of
	 * moving it; only beside `continuesAtMs`. */
	readonly heldReason?: RecoveryHold;
	/** The name of the account it waits for; absent for the provider's own
	 * login. */
	readonly heldAccount?: string;
	/** Recovery is moving its expired sign-in to another account, so it reads
	 * connecting. */
	readonly switchingAccount?: true;
	/** Its quota group's limit stopped it and nothing continues it by itself:
	 * when the group runs again. Only while the agent shows the error. */
	readonly limitResetsAtMs?: number;
	/** Since when it rests: its backend stopped it while it was idle, and a
	 * message or a person wakes it. Only while no session of it runs. */
	readonly restingSinceMs?: number;
}

export interface AgentRowFacts extends AgentRecoveryNote {
	readonly agentId: string;
	readonly title: string;
	readonly state?: AgentDisplayState;
	/** It rests, and its last turn had failed (`"limit"` for a usage/rate limit). */
	readonly restsAfterFailure?: boolean | "limit";
	/** True when `state` is a quiet fallback mark and nothing reported a state
	 * (such as a plain shell running no provider). */
	readonly stateUnreported?: boolean;
	readonly needsPerson?: NeedsPerson;
	/** Whether the agent has a result in the surface's own window. */
	readonly hasResult?: boolean;
	/** Whether that result has not been looked at in this window. A surface
	 * that lists only unread results (Next up) leaves it out. */
	readonly unread?: boolean;
	/** When the wait or result began; absent when unseen. */
	readonly sinceMs?: number;
	readonly projectName?: string;
	/** The project the row's surroundings already name: the heading of the
	 * project group it is listed in, or the manager it is listed under. The
	 * row does not say it again; a project of its own that differs, and every
	 * row of a flat list, still shows. */
	readonly projectNamedAbove?: string;
	/** The checkout's branch, from a surface where the project alone does
	 * not say which checkout the agent works in (a Space's status card). */
	readonly branch?: string;
	readonly spaceName?: string;
	/** Where the agent runs, in words, when the row's surroundings leave that
	 * open: on another backend than the agent it is listed under, or on a
	 * server while its repository has copies on other computers ("on
	 * build-box", and whether that backend can be reached). */
	readonly location?: string;
	/** Titles of the agents above this one, outermost first. */
	readonly path?: readonly string[];
	readonly managed?: AgentRowManagedSummary;
	/** What the pending approval asks, as the Host projected it. */
	readonly approval?: { readonly toolName: string; readonly summary?: string };
	/** What the pending question asks, as the Host projected it: the
	 * questions' texts, in order. */
	readonly questions?: readonly string[];
	/** The program's own report that it waits on its person or failed, for
	 * a row the needs-person authority put here. `app` is the name the
	 * report reads by: its provider's, else the program's own token. */
	readonly programNotice?: {
		readonly kind: ProgramStatusNoticeKind;
		readonly app?: string;
		readonly message?: string;
	};
	/** The provider's name, for a wait that no report of its program names. */
	readonly providerName?: string;
	/** Why the Host itself waits on the person, for a row the needs-person
	 * authority put here: a dialog the program shows in its terminal, or the
	 * messages its unsent text holds. */
	readonly hostWait?: AgentHostWait;
	/** The last prompt the agent was given. */
	readonly prompt?: string;
}

/** `continuesAtMs` and `switchingAccount` say what the agent's recovery does
 * by itself, on a row with no other status. */
export interface AgentRowModel extends AgentRecoveryNote {
	readonly agentId: string;
	readonly title: string;
	readonly dot: {
		readonly state?: AgentDisplayState;
		readonly unread: boolean;
		readonly unnamed?: true;
	};
	readonly status?: AgentRowStatus;
	readonly sinceMs?: number;
	/** Where the agent is, in reading order: the server it runs on when its
	 * surroundings leave that open, project, branch, then Space. */
	readonly context: readonly string[];
	readonly path?: readonly string[];
	readonly managed?: AgentRowManagedSummary;
	readonly activity?: AgentRowActivity;
}

/** Facts that are missing stay missing: no placeholder, no "top level"
 * label, and every agent still gets a row. */
export function agentRowModel(facts: AgentRowFacts): AgentRowModel {
	const status = agentRowStatus(
		facts.needsPerson,
		facts.hasResult,
		facts.needsPerson ? facts.hostWait : undefined,
	);
	const project =
		facts.projectName === facts.projectNamedAbove
			? undefined
			: facts.projectName;
	const context = [
		facts.location,
		project,
		facts.branch,
		facts.spaceName,
	].filter((value): value is string => Boolean(value));
	const activity = agentRowActivity(facts, status);
	// A start that waits for the person's answer about its folder has no
	// running agent to report a state; the row's words say what it waits for.
	const folderWaits = status?.kind === "folder_trust";
	const dotState = folderWaits
		? "input"
		: facts.state
			? recoveryAdjustedDisplayState(shownAgentState(facts.state, facts.restsAfterFailure), facts.continuesAtMs)
			: undefined;
	return {
		agentId: facts.agentId,
		title: facts.title,
		// A result nobody has looked at keeps the unread ring.
		dot: {
			state: dotState && restingMarkState(dotState, facts.restingSinceMs),
			unread: status?.kind === "result" && facts.unread !== false,
			...(facts.stateUnreported || folderWaits ? { unnamed: true as const } : {}),
		},
		...(status ? { status } : {}),
		...(facts.sinceMs === undefined ? {} : { sinceMs: facts.sinceMs }),
		context,
		...(facts.path && facts.path.length > 0 ? { path: facts.path } : {}),
		...(facts.managed && facts.managed.count > 0
			? { managed: facts.managed }
			: {}),
		...(activity ? { activity } : {}),
		...agentRecoveryNote(facts, dotState, status !== undefined),
	};
}

/** What a row says its agent's recovery does by itself: a limit nothing
 * continues, which says why the agent stopped on its error, listed or not;
 * otherwise nothing when the row already says why it is listed; a sign-out
 * recovery is moving; that it rests; otherwise its backend's usage-limit wait, unless the
 * agent is working again (a person answered before the reset). */
export function agentRecoveryNote(
	recovery: AgentRecoveryNote,
	state: AgentDisplayState | undefined,
	listed: boolean,
): AgentRecoveryNote {
	if (recovery.limitResetsAtMs !== undefined && isFailedDisplayState(state)) {
		return { limitResetsAtMs: recovery.limitResetsAtMs };
	}
	if (listed) return {};
	if (recovery.switchingAccount) return { switchingAccount: true };
	if (recovery.restingSinceMs !== undefined && (!state || state === "exited" || state === "unknown" || isFailedDisplayState(state)))
		return { restingSinceMs: recovery.restingSinceMs };
	if (recovery.continuesAtMs === undefined || state === "working") return {};
	return {
		continuesAtMs: recovery.continuesAtMs,
		...(recovery.fault ? { fault: recovery.fault } : {}),
		...(recovery.heldReason
			? {
					heldReason: recovery.heldReason,
					...(recovery.heldAccount
						? { heldAccount: recovery.heldAccount }
						: {}),
				}
			: {}),
	};
}

export function agentRowStatus(
	needsPerson: NeedsPerson | undefined,
	result: boolean | undefined,
	hostWait?: AgentHostWait,
): AgentRowStatus | undefined {
	if (needsPerson?.reason === "unexpected_exit") {
		return { kind: needsPerson.signIn ? "sign_in_exit" : "unexpected_exit" };
	}
	if (needsPerson?.reason === "input" && hostWait?.reason === "held_prompts") {
		return { kind: "held_prompts", count: hostWait.count };
	}
	if (needsPerson) return { kind: needsPerson.reason };
	return result ? { kind: "result" } : undefined;
}

function agentRowActivity(
	facts: AgentRowFacts,
	status: AgentRowStatus | undefined,
): AgentRowActivity | undefined {
	// The held messages are the whole of it; the status line says so.
	if (status?.kind === "held_prompts") return undefined;
	if (status?.kind === "approval" && facts.approval) {
		return {
			kind: "approval",
			toolName: facts.approval.toolName,
			...(facts.approval.summary ? { summary: facts.approval.summary } : {}),
		};
	}
	const [question, ...more] = facts.questions ?? [];
	if (status?.kind === "input" && question) {
		return { kind: "question", question: oneLine(question), more: more.length };
	}
	const hostWait = facts.needsPerson ? facts.hostWait : undefined;
	// Both stand before the agent reports anything, so a report still here is
	// older.
	if (hostWait?.reason === "first_run_prompt") {
		return { kind: "terminal_wait", reason: "code_mode" };
	}
	if (hostWait?.reason === "start_held") {
		return { kind: "terminal_wait", reason: "start" };
	}
	// A program's report only ever adds to a wait the authority already
	// found; on a result it is history. A wait reads in Dure's words with the
	// provider's name, and the program's own words follow only when they read
	// as words, not as a label for its state.
	const notice = facts.needsPerson ? facts.programNotice : undefined;
	const app = notice?.app ? { app: notice.app } : {};
	if (notice?.kind === "error") {
		if (notice.message) {
			return { kind: "program_failure", message: notice.message, ...app };
		}
	} else if (notice || hostWait?.reason === "terminal_dialog" || hostWait?.reason === "resume_choice") {
		const message =
			notice?.message && readableProgramMessage(notice.message)
				? { message: notice.message }
				: {};
		return {
			kind: "terminal_wait",
			reason: notice ? WAIT_REASON[notice.kind] : "dialog",
			...app,
			...message,
		};
	}
	// Only a terminal's Host says that its provider is signed out.
	if (status?.kind === "sign_in") {
		return {
			kind: "terminal_wait",
			reason: "auth",
			...(facts.providerName ? { app: facts.providerName } : {}),
		};
	}
	const prompt = facts.prompt && oneLine(markdownPlainText(facts.prompt));
	return prompt ? { kind: "asked", text: prompt } : undefined;
}

/** One line: a multi-line text reads as its words, not its layout. */
function oneLine(text: string): string {
	return text.replace(/\s+/g, " ").trim();
}
