/**
 * The phone's words for the shared agent row (`@/lib/agents/agentRowModel`).
 *
 * The row model decides what a row says, as semantic values: why a person is
 * needed, why it is held. This file turns them into this app's copy, as the
 * desktop's `AgentRow` turns them into its own. A status or a count never gets
 * a second meaning here.
 */

import type {
	AgentRecoveryNote,
	AgentRowStatus,
} from "@/lib/agents/agentRowModel";
import { parseTurnFailureRecord } from "@/lib/agents/chat/turnFailureRecord";
import { DELIVERY_UNCONFIRMED_CODE } from "@/lib/agents/chat/unconfirmedDelivery";
import { limitResets, presentTurnFailure, turnFailureRowCopy } from "@/lib/agents/chat/turnFailureReason";
import { restedFor } from "@/lib/agents/restedFor";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { compactDurationIn } from "@/lib/ui/compactDuration";
import { currentLanguage, t } from "./i18n";
import { partsAround, type TextPart } from "./textParts";

/** A catalog failure has the desktop's facts, but never a provider message
 * or the prompt needed to retry it. Unknown reasons leave the generic label. */
export function listedTurnFailure(value: unknown) {
	const failure = parseTurnFailureRecord(value);
	if (!failure) return undefined;
	const { reason, cause } = failure;
	const evidence = cause?.error === DELIVERY_UNCONFIRMED_CODE ? { ...cause, unconfirmed: true as const } : cause;
	return { ...presentTurnFailure(reason, evidence), row: turnFailureRowCopy(reason, evidence) };
}

export function failureRowText(failure: ReturnType<typeof listedTurnFailure>, atLimit: boolean): string {
	return t(failure?.row ?? (atLimit ? "agents.status.limitReached" : "agents.chat.lifecycle.turn_failed"));
}

/** Why only a person can move the agent forward. "result" is not a wait. */
export type NeedsPersonStatus = Exclude<
	AgentRowStatus,
	{ readonly kind: "result" }
>;

const NEEDS_PERSON_TEXT: Readonly<
	Record<Exclude<NeedsPersonStatus["kind"], "held_prompts">, string>
> = {
	approval: "home.needsYou.approval",
	input: "home.needsYou.input",
	sign_in: "agents.status.signedOutGuidance",
	error: "agents.chat.lifecycle.turn_failed",
	unexpected_exit: "home.needsYou.unexpectedExit",
	sign_in_exit: "home.needsYou.signInExit",
	start_failed: "agents.startFailure.general",
	folder_trust: "agents.startFailure.folderWaiting",
};

/** The words that name where the person acts, for an agent on a server:
 * there, not on the computer. Any other reason reads the same anywhere. */
const NEEDS_PERSON_ON_SERVER_TEXT: Readonly<
	Partial<Record<NeedsPersonStatus["kind"], string>>
> = {
	sign_in_exit: "home.needsYou.signInExitServer",
};

function needsPersonText(status: NeedsPersonStatus): string {
	if (status.kind === "held_prompts") {
		return status.count === 1
			? t("home.needsYou.heldPrompts.one")
			: t("home.needsYou.heldPrompts.other", { n: status.count });
	}
	return t(NEEDS_PERSON_TEXT[status.kind]);
}

/**
 * Why only a person can move the agent forward, as runs to draw. `server` is
 * the server the agent runs on, as home labels it; absent for an agent on the
 * computer. Where the words name it, it stays whole (`partsAround`).
 */
export function needsPersonParts(status: NeedsPersonStatus, server?: string): TextPart[] {
	const template = server ? NEEDS_PERSON_ON_SERVER_TEXT[status.kind] : undefined;
	if (!server || !template) return [{ text: needsPersonText(status) }];
	return partsAround(template, "server", server);
}

const HELD_TEXT: Readonly<
	Record<NonNullable<AgentRecoveryNote["heldReason"]>, string>
> = {
	pinned: "home.row.heldPinned",
	unlisted: "home.row.heldUnlisted",
	outside_group: "home.row.heldOutsideGroup",
	other_organization: "home.row.heldOtherOrganization",
	project_accounts: "home.row.heldProjectAccounts",
};

/** That the agent rests and for how long (#3928), or what its recovery does by itself, in the desktop's words: when
 * it continues after its usage limit resets (the time alone today, with the
 * weekday on another day) and, when recovery keeps it on its account, which
 * account and why; or that it is switching account; undefined when the note
 * says neither. The time leads the sentence, and a stopped Work row shows the
 * whole line without clamping. A pin is the row's lock (`homeSessionRow.ts`),
 * not words. */
export function recoveryText(
	note: AgentRecoveryNote,
	nowMs: number,
): string | undefined {
	if (note.switchingAccount) return t("home.row.switchingAccount");
	if (note.restingSinceMs !== undefined) {
		const rested = restedFor(note.restingSinceMs, nowMs);
		return rested
			? t("home.row.restingFor", { time: compactDurationIn(currentLanguage(), rested) })
			: t("home.row.resting");
	}
	if (note.limitResetsAtMs !== undefined && note.limitResetsAtMs > nowMs) {
		return t("home.row.limitReached", {
			time: clockTimeLabel(note.limitResetsAtMs, currentLanguage(), nowMs),
		});
	}
	if (note.continuesAtMs === undefined) return undefined;
	const time = clockTimeLabel(
		note.continuesAtMs,
		currentLanguage(),
		nowMs,
	);
	return note.heldReason
		? t(HELD_TEXT[note.heldReason], {
				account: note.heldAccount ?? t("account.default"),
				time,
			})
		: t("home.row.continuesAt", { time });
}

/** When an agent goes on by itself after its limit's reset, as its card says it;
 * nothing once that time has passed (#4621). */
export function continuesAfterResetText(continuesAtMs: number | undefined, nowMs = Date.now()): string | undefined {
	if (continuesAtMs === undefined || continuesAtMs <= nowMs) return undefined;
	return t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(continuesAtMs, currentLanguage(), nowMs) });
}

/** When the usage limit that stopped an agent's turn resets, as its card says
 * it under why; nothing once that time has passed (#4588). */
export function limitResetsText(resetsAtMs: number | undefined, nowMs = Date.now()): string | undefined {
	if (resetsAtMs === undefined || resetsAtMs <= nowMs) return undefined;
	const { key, vars } = limitResets(resetsAtMs, currentLanguage(), nowMs);
	return t(key, vars);
}
