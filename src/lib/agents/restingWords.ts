import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

/** What a list says of an agent that rests (#3928): that it does, and for how
 * long in its largest unit ("Resting · 2 days"). In its first minute, only
 * that it does. */
export function restingText(sinceMs: number, nowMs: number = Date.now()): string {
	const ms = nowMs - sinceMs;
	if (ms < MINUTE_MS) return t("agents.row.resting");
	const time =
		ms < HOUR_MS
			? compactDuration([[Math.floor(ms / MINUTE_MS), "minute"]])
			: ms < DAY_MS
				? compactDuration([[Math.floor(ms / HOUR_MS), "hour"]])
				: compactDuration([[Math.floor(ms / DAY_MS), "day"]]);
	return t("agents.row.restingFor", { time });
}
