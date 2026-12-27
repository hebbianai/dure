import type { TurnFailureDetail } from "@/lib/agents/chat/turnFailureReason";
import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";

const LIMIT_WORDS = /^\s*You've hit your (.{1,60}?) limit/;

/** The one model whose own limit stopped a turn, if it was one's. What the
 * account's usage says decides, unless the provider named another limit in
 * its message; without a reading that message does, where the name is the
 * agent's model or one the account reports a window for. "Extra usage" is
 * neither. */
export function modelLimitOf({
	words,
	model,
	observed,
}: {
	readonly words: TurnFailureDetail | null | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly observed: Pick<AccountUsageObservation, "full" | "modelWindows"> | undefined;
}): string | undefined {
	const full = observed?.full;
	if (full && full.model === undefined) return undefined;
	const named = typeof words === "string" ? LIMIT_WORDS.exec(words)?.[1] : undefined;
	if (named === undefined) return full?.model;
	// A model's name is capitalized; "5-hour" and "weekly" are over every model.
	if (!/^\p{Lu}/u.test(named)) return undefined;
	const family = familyWords(named)[0];
	const known = [model ?? "", ...(observed?.modelWindows ?? [])].flatMap(familyWords);
	return family !== undefined && known.includes(family) ? named : undefined;
}

/** The words of a model's name that tell it from the provider's others: not
 * its version, nor the name they all share. */
const familyWords = (name: string) =>
	(name.toLowerCase().match(/[a-z]+/g) ?? []).filter((word) => word !== "claude" && word !== "gpt");
