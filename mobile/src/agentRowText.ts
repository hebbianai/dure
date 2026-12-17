/**
 * The phone's words for the shared agent row (`@/lib/agents/agentRowModel`).
 *
 * The row model decides what a row says, as semantic values: why a person is
 * needed, the agents above it, what it manages. This file turns them into this
 * app's copy, as the desktop's `AgentRow` turns them into its own. A status or
 * a count never gets a second meaning here.
 */

import type {
	AgentRecoveryNote,
	AgentRowManagedSummary,
	AgentRowStatus,
} from "@/lib/agents/agentRowModel";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { currentLanguage, t } from "./i18n";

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

/** One run of a line's words; `whole` is a run the line must not break. */
export interface TextPart {
	readonly text: string;
	readonly whole?: true;
}

/** Where a name goes in a template, so the words around it stay the
 * language's own. Never in the text a person sees or copies. */
const SLOT = "\u0000";

/**
 * Why only a person can move the agent forward, as runs to draw. `server` is
 * the server the agent runs on, as home labels it; absent for an agent on the
 * computer. Where the words name it, the name and the letters joined to it
 * (a particle, a full stop) are one whole run, so a host name is not cut at
 * its hyphen; the text itself stays plain.
 */
export function needsPersonParts(status: NeedsPersonStatus, server?: string): TextPart[] {
	const template = server ? NEEDS_PERSON_ON_SERVER_TEXT[status.kind] : undefined;
	if (!server || !template) return [{ text: needsPersonText(status) }];
	const [before, after = ""] = t(template, { server: SLOT }).split(SLOT);
	const lead = /\S*$/.exec(before)?.[0] ?? "";
	const tail = /^\S*/.exec(after)?.[0] ?? "";
	const parts: TextPart[] = [
		{ text: before.slice(0, before.length - lead.length) },
		{ text: lead + server + tail, whole: true },
		{ text: after.slice(tail.length) },
	];
	return parts.filter((part) => part.text !== "");
}

/** The agents above this one, outermost first, on one line. */
export function agentPathText(path: readonly string[]): string {
	return path.join(" › ");
}

/** What the agent manages over its whole subtree; zero counts say nothing. */
export function managedText(managed: AgentRowManagedSummary): string {
	return [
		t("home.row.manages", { n: managed.count }),
		managed.needsPerson > 0
			? t("home.row.managedNeedYou", { n: managed.needsPerson })
			: undefined,
		managed.working > 0
			? t("home.row.managedWorking", { n: managed.working })
			: undefined,
	]
		.filter((part): part is string => part !== undefined)
		.join(" · ");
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
