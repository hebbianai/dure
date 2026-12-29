/**
 * Mobile copy, quiet-state precedence, and quiet conversation bar rendering for
 * unfinished agents (#4859). Consumes shared rules from
 * `@/lib/work/unfinishedCopy` so desktop and phone never diverge.
 */

import "./workWaits.css";
import "./talkView.css";
import {
	branchWrapParts,
	type SessionUnfinished,
	type UnfinishedDetailClause,
	unfinishedDetailClauses,
	unfinishedHeadlineKey,
} from "@/lib/work/unfinishedCopy";
import { actionError, type AgentChatNotice } from "./agentChat";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";
import type { AgentChatActionAnswer } from "./ipc";
import type { RequestPresses } from "./requestPress";
import { createTalkAskArea } from "./talkAskArea";
import { drawParts, type TextPart } from "./textParts";
import type {
	GoOnFailure,
	UnfinishedDismissState,
	UnfinishedGoOnState,
} from "./unfinishedChoices";

const SLOT = "\u0000";
const JOINED = new RegExp(`(\\S*${SLOT}\\S*)`);

/** Formats one detail clause into `TextPart[]` so branch names break only
 * after `/` (never inside a hyphenated segment) and keep any trailing Korean
 * particle attached to the last segment. */
function detailClauseParts(clause: UnfinishedDetailClause): TextPart[] {
	if (!clause.branch) {
		return [{ text: t(clause.key, clause.vars) }];
	}
	const segments = branchWrapParts(clause.branch);
	if (segments.length === 0) {
		return [{ text: t(clause.key, clause.vars) }];
	}
	const template = t(clause.key, { ...clause.vars, branch: SLOT });
	const parts: TextPart[] = [];
	for (const piece of template.split(JOINED)) {
		if (!piece) continue;
		const at = piece.indexOf(SLOT);
		if (at < 0) {
			parts.push({ text: piece });
			continue;
		}
		const prefix = piece.slice(0, at);
		const suffix = piece.slice(at + SLOT.length);
		for (let i = 0; i < segments.length; i++) {
			const lead = i === 0 ? prefix : "";
			const tail = i === segments.length - 1 ? suffix : "";
			parts.push({ text: `${lead}${segments[i]}${tail}`, whole: true });
		}
	}
	return parts;
}

/** Concise detail parts joined with ` · `, or empty when none applies. */
function unfinishedDetailParts(entry: SessionUnfinished): TextPart[] {
	const clauses = unfinishedDetailClauses(entry);
	const parts: TextPart[] = [];
	for (let i = 0; i < clauses.length; i++) {
		if (i > 0) parts.push({ text: " · " });
		parts.push(...detailClauseParts(clauses[i]));
	}
	return parts;
}

/** Full quiet summary line rendered beneath an unfinished agent's name in
 * Work, wrapping whole with slash-only branch breaks. */
export function unfinishedRowParts(entry: SessionUnfinished): TextPart[] {
	const headline = t(unfinishedHeadlineKey(entry.trigger));
	const detail = unfinishedDetailParts(entry);
	if (detail.length === 0) return [{ text: headline }];
	return [{ text: `${headline} · ` }, ...detail];
}

/** Structured copy parts rendered inside the quiet conversation bar. */
function unfinishedBarParts(entry: SessionUnfinished): {
	readonly headline: string;
	readonly detailParts: readonly TextPart[];
	readonly lastSentence?: string;
} {
	return {
		headline: t(unfinishedHeadlineKey(entry.trigger)),
		detailParts: unfinishedDetailParts(entry),
		...(entry.lastSentence ? { lastSentence: entry.lastSentence } : {}),
	};
}

/** Single mobile predicate for whether a quiet agent state allows surfacing an
 * unfinished notice without hiding higher-priority active, waiting, error,
 * recovery, or unreachable states. */
export function presentationAllowsUnfinished(input: {
	readonly reachable: boolean;
	readonly displayState?: string;
	readonly hasNeed?: boolean;
	readonly asksLead?: boolean;
	readonly switchingAccount?: boolean;
	readonly heldPrompts?: number;
	readonly terminalDialog?: boolean;
	readonly continuesAtMs?: number;
	readonly recoveryFault?: unknown;
	readonly restingAfterFailure?: boolean;
}): boolean {
	if (
		!input.reachable ||
		input.hasNeed ||
		input.asksLead ||
		input.switchingAccount ||
		input.heldPrompts !== undefined ||
		input.terminalDialog ||
		input.continuesAtMs !== undefined ||
		input.recoveryFault !== undefined ||
		input.restingAfterFailure
	) {
		return false;
	}
	return (
		input.displayState === undefined ||
		input.displayState === "exited" ||
		input.displayState === "waiting"
	);
}

const DISMISS_FAILED: Partial<Record<UnfinishedDismissState, string>> = {
	refused: "work.unfinished.dismissFailed",
	unavailable: "work.unfinished.dismissFailed",
	not_reached: "agentChat.notReached",
};

interface RenderUnfinishedCardOptions {
	readonly entry: SessionUnfinished;
	/** Unique card identity for `RequestPresses` (e.g. hub + agent + episode). */
	readonly requestKey: string;
	readonly presses: RequestPresses;
	readonly dismissState?: UnfinishedDismissState;
	readonly onDismiss?: () => void;
	readonly goOnState?: UnfinishedGoOnState;
	readonly onGoOn?: () => void;
}

/** Renders the quiet neutral unfinished bar above a conversation's composer or
 * closed footer (Talk, Chat-owned agent, and Ended/resting transcript views). */
export function renderUnfinishedCard(
	options: RenderUnfinishedCardOptions,
): HTMLElement {
	const { entry, requestKey, presses, dismissState, onDismiss, goOnState, onGoOn } =
		options;
	const { headline, detailParts, lastSentence } = unfinishedBarParts(entry);
	const item = element(
		"li",
		"needs-you__card talk-ask talk-ask--offer talk-ask--unfinished",
	);
	item.dataset.request = requestKey;
	item.dataset.unfinished = entry.episode;

	const head = element("p", "talk-ask__unfinished-head");
	head.setAttribute("role", "status");
	head.append(element("span", "talk-ask__unfinished-title", headline));
	if (detailParts.length > 0) {
		const detail = element("span", "talk-ask__unfinished-detail");
		detail.append(" · ", ...drawParts(detailParts));
		head.append(detail);
	}
	item.append(head);

	if (lastSentence) {
		const quote = element("p", "talk-ask__unfinished-quote", `“${lastSentence}”`);
		withMessageLang(quote, lastSentence);
		item.append(quote);
	}

	const dismissProblem = dismissState && DISMISS_FAILED[dismissState];
	const goOnProblem =
		typeof goOnState === "object"
			? goOnState.failed || t("agentChat.refused.unavailable")
			: undefined;
	const problemText = goOnProblem ?? (dismissProblem ? t(dismissProblem) : undefined);
	if (problemText) {
		const problem = element("p", "needs-you__problem", problemText);
		problem.setAttribute("role", "alert");
		item.append(problem);
	}

	const showDismiss = entry.dismissable === true && onDismiss !== undefined;
	const showGoOn = onGoOn !== undefined;
	if (showDismiss || showGoOn) {
		presses.place([requestKey]);
		const actions = element("div", "needs-you__actions");
		const busyDismiss =
			dismissState === "sending" || dismissState === "dismissed";
		const sendingGoOn = goOnState === "sending";
		const busyGoOn = sendingGoOn || goOnState === "sent";
		if (showDismiss) {
			const fine = element("button", "needs-you__action", t("work.unfinished.itsFine"));
			fine.type = "button";
			presses.wire(fine, requestKey, () => busyDismiss || sendingGoOn, onDismiss);
			actions.append(fine);
		}
		if (showGoOn) {
			const goOn = element(
				"button",
				"needs-you__action needs-you__action--primary",
				t("work.unfinished.goOn"),
			);
			goOn.type = "button";
			presses.wire(goOn, requestKey, () => busyGoOn || busyDismiss, onGoOn);
			actions.append(goOn);
		}
		item.append(actions);
	}

	return item;
}

/** Classifies a Chat-owned agent's Go on send outcome from `sendMessage`'s
 * returned `{ result, said }`, independent of whether the view was disposed
 * while the request was in flight (#4859). */
function agentChatGoOnFailure(
	result: AgentChatActionAnswer | undefined,
	said: AgentChatNotice | undefined,
	formatNotice: (notice: AgentChatNotice) => string,
): GoOnFailure | undefined {
	if (said?.giveBack) {
		const rejected = result?.state === "refused" && result.code === "rejected";
		return {
			failed: formatNotice(said),
			clearPostId: rejected ? "definite" : false,
			postUnsure: !result || (result.state !== "done" && result.state !== "refused"),
		};
	}
	if (!result) {
		return {
			failed: formatNotice(actionError("send")),
			clearPostId: false,
			postUnsure: true,
		};
	}
	return undefined;
}

/** Mounts the quiet unfinished bar above a Chat-owned agent's composer while
 * idle with no higher-priority state (#4859). */
export function createAgentChatUnfinishedArea(options: {
	readonly canShow: () => boolean;
	readonly render: (
		sendGoOn: (actionId: string) => Promise<GoOnFailure | undefined>,
	) => HTMLElement | undefined;
	readonly sendGoOn: (
		actionId: string,
	) => Promise<{
		readonly result?: AgentChatActionAnswer;
		readonly said?: AgentChatNotice;
	}>;
	readonly formatNotice: (notice: AgentChatNotice) => string;
	readonly afterSend: (failed: boolean) => void;
	readonly resized: () => void;
}) {
	return createTalkAskArea({
		card: () => {
			if (!options.canShow()) return undefined;
			return options.render(async (id) => {
				const { result, said } = await options.sendGoOn(id);
				const failure = agentChatGoOnFailure(result, said, options.formatNotice);
				options.afterSend(failure !== undefined);
				return failure;
			});
		},
		aboutChanged: () => {},
		resized: options.resized,
	});
}
