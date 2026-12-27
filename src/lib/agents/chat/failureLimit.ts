import type { FailureLimit, TurnFailureDetail, TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";

const LIMIT_WORDS = /^\s*You've hit your (.{1,60}?) limit/;

/** The limit that stopped a turn, as far as it is known: one model's own, or
 * the account's, and when it resets. What the account's usage says decides,
 * unless the provider named another limit in its message; without a reading
 * that message does, where the name is the agent's model or one the account
 * reports a window for. "Extra usage" is no model. */
export function failureLimitOf({
	reason,
	words,
	model,
	failedAtMs,
	observed,
}: {
	readonly reason: TurnFailureReason;
	readonly words: TurnFailureDetail | null | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	/** When the turn failed. */
	readonly failedAtMs?: number;
	readonly observed: Pick<AccountUsageObservation, "full" | "modelWindows" | "groups"> | undefined;
}): FailureLimit | undefined {
	const full = observed?.full;
	// Such a login has no limit but its groups'. The model's own stopped the
	// turn, also while the reading is from before it was full. A later reading
	// that shows only another one full says the model has changed since.
	if (observed?.groups) {
		const { own, names, withRoom, full: usedUp, readAtMs } = observed.groups;
		const readSince = failedAtMs !== undefined && readAtMs !== null && readAtMs >= failedAtMs;
		const atLimit = reason === "usage_limit";
		const stopped =
			usedUp.find(({ group }) => group === own) ??
			(atLimit && readSince && usedUp.length === 1 ? usedUp[0] : undefined);
		// Too many requests at once isn't a used-up group.
		if (!stopped && !atLimit) return undefined;
		return {
			model: stopped?.group ?? own,
			groups: { names, withRoom },
			...(stopped?.resetsAtMs !== undefined && { resetsAtMs: stopped.resetsAtMs }),
		};
	}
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

/** The words of a model's name that tell it from the provider's others: not
 * its version, nor the name they all share. */
const familyWords = (name: string) =>
	(name.toLowerCase().match(/[a-z]+/g) ?? []).filter((word) => word !== "claude" && word !== "gpt");
