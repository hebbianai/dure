import { t } from "@/lib/i18n";
import type { HoverFact, HoverFactGroup } from "@/lib/ui/hoverFacts";
import type {
	ProviderUsageView,
	UsageLimitRow,
} from "@/lib/usage/providerUsageView";

/** What a usage ring's hover shows: the popover's own limits in a compact
 * form, so that hover and click never say different things. */
export interface UsageHover {
	/** The provider and, where Dure knows it, the account. */
	heading: string;
	groups: HoverFactGroup[];
	/** What a screen reader says: one short sentence for each limit. */
	spoken: string[];
}

const usedLabel = (pct: number) =>
	t("usage.limit.used", { pct: Math.round(pct) });

function limitFact(limit: UsageLimitRow, label: string): HoverFact {
	const { id, pct, reached } = limit;
	const detail = limit.resetsIn ?? limit.reset ?? undefined;
	return pct == null
		? { id, label, detail }
		: { id, label, detail, value: usedLabel(pct), share: { pct, reached } };
}

/** Limits in their order. A group of models with more than one limit is named
 * once, over them; every other limit says whose it is itself. */
function limitGroups(limits: readonly UsageLimitRow[]): HoverFactGroup[] {
	const groups: { name?: string; facts: HoverFact[] }[] = [];
	for (const limit of limits) {
		const shared =
			limit.group != null &&
			limits.filter(({ group }) => group === limit.group).length > 1;
		const name = shared ? (limit.group ?? undefined) : undefined;
		const fact = limitFact(limit, (shared && limit.period) || limit.label);
		const last = groups[groups.length - 1];
		if (last && last.name === name) last.facts.push(fact);
		else groups.push({ name, facts: [fact] });
	}
	return groups;
}

export function usageHover(
	{ limits, notices }: Pick<ProviderUsageView, "limits" | "notices">,
	provider: string,
	account: string | undefined,
): UsageHover {
	const heading = account ? `${provider} · ${account}` : provider;
	// Without a limit, the popover's first notice says why there is none.
	const [note] = notices;
	if (limits.length === 0) {
		return {
			heading,
			groups: note ? [{ facts: [{ id: "note", label: note }] }] : [],
			spoken: note ? [note] : [],
		};
	}
	return {
		heading,
		groups: limitGroups(limits),
		spoken: limits.map(({ label, pct, reset }) =>
			[label, pct == null ? null : usedLabel(pct), reset]
				.filter(Boolean)
				.join(", "),
		),
	};
}
