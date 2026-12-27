import type { FailureLimit, TurnFailureDetail } from "@/lib/agents/chat/turnFailureReason";
import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";

const LIMIT_WORDS = /^\s*You've hit your (.{1,60}?) limit/;

/** The limit that stopped a turn, as far as it is known: one model's own, or
 * the account's, and when it resets. What the account's usage says decides,
 * unless the provider named another limit in its message; without a reading
 * that message does, where the name is the agent's model or one the account
 * reports a window for. "Extra usage" is no model. */
export function failureLimitOf({
	words,
	model,
	observed,
}: {
	readonly words: TurnFailureDetail | null | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly observed: Pick<AccountUsageObservation, "full" | "modelWindows"> | undefined;
}): FailureLimit | undefined {
	const full = observed?.full;
	if (full && full.model === undefined) return full;
	const named = typeof words === "string" ? LIMIT_WORDS.exec(words)?.[1] : undefined;
	if (named === undefined) return full;
	// A model's name is capitalized; "5-hour" and "weekly" are over every model.
	if (!/^\p{Lu}/u.test(named)) return undefined;
	const family = familyWords(named)[0];
	if (family === undefined) return undefined;
	if (full && familyWords(full.model ?? "").includes(family)) return { ...full, model: named };
	const known = [model ?? "", ...(observed?.modelWindows ?? [])].flatMap(familyWords);
	return known.includes(family) ? { model: named } : undefined;
}

/** The limit that stopped a turn, by what `observe` reads of its account for
 * an agent on one model. Where the provider named the model of an agent
 * whose own isn't known, that model's window says when it resets. */
export function readFailureLimit({
	words,
	model,
	observe,
}: {
	readonly words: TurnFailureDetail | null | undefined;
	readonly model: string | null | undefined;
	readonly observe: (model: string | null | undefined) => Parameters<typeof failureLimitOf>[0]["observed"];
}): FailureLimit | undefined {
	const limitOf = (ran: string | null | undefined) =>
		failureLimitOf({ words, model: ran, observed: observe(ran) });
	const first = limitOf(model);
	return first?.model !== undefined && first.resetsAtMs === undefined
		? (limitOf(first.model) ?? first)
		: first;
}

/** The words of a model's name that tell it from the provider's others: not
 * its version, nor the name they all share. */
const familyWords = (name: string) =>
	(name.toLowerCase().match(/[a-z]+/g) ?? []).filter((word) => word !== "claude" && word !== "gpt");
