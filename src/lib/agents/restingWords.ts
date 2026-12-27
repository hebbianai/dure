import { restedFor } from "@/lib/agents/restedFor";
import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";

/** What a list says of an agent that rests (#3928): that it does, and for how
 * long in its largest unit ("Resting · 2 days"). In its first minute, only
 * that it does. */
export function restingText(sinceMs: number, nowMs: number = Date.now()): string {
	const rested = restedFor(sinceMs, nowMs);
	return rested ? t("agents.row.restingFor", { time: compactDuration(rested) }) : t("agents.row.resting");
}
