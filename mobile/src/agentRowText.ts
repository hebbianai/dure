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
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { currentLanguage, t } from "./i18n";
import { partsAround, type TextPart } from "./textParts";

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
	error: "home.needsYou.error",
	unexpected_exit: "home.needsYou.unexpectedExit",
	sign_in_exit: "home.needsYou.signInExit",
	start_failed: "agents.startFailure.general",
	folder_trust: "agents.startFailure.folderWaiting",
};

/** The words that name the server, for an agent on one: the person acts in
 * another place than for the computer's own. Any other reason reads the same. */
const NEEDS_PERSON_ON_SERVER_TEXT: Readonly<
	Partial<Record<NeedsPersonStatus["kind"], string>>
> = {
	sign_in_exit: "home.needsYou.signInExitServer",
	// A phone answers only its computer's own questions.
	folder_trust: "agents.startFailure.folderWaitingServer",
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
	other_organization: "home.row.heldOtherOrganization",
};

/** What the agent's recovery does by itself, in the desktop's words: when
 * it continues after its usage limit resets (the time alone today, with the
 * weekday on another day) and, when recovery keeps it on its account, which
 * account and, for another organization, why; or that it is switching
 * account; undefined when the note says neither. The time comes first, so a
 * narrow row cuts the account or the reason, never the time. A pin is the
 * row's lock (`homeSessionRow.ts`), not words. */
export function recoveryText(
	note: AgentRecoveryNote,
	nowMs: number,
): string | undefined {
	if (note.switchingAccount) return t("home.row.switchingAccount");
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
