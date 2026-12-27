import { timeUntilIn } from "@/lib/ui/compactDuration";
import { currentLanguage } from "./i18n";
import type { LaunchNotice } from "./newAgent";
import { partsAround, type TextPart } from "./textParts";

/** Which account a new agent got when the person picked none, and why. */
export function launchLine({ reason, name = "", leftPercent: left, resetsAtMs }: LaunchNotice, nowMs: number): TextPart[] {
	// Once the week has ended, its numbers say nothing any more.
	if (reason !== "first" || left === undefined || (resetsAtMs !== undefined && resetsAtMs <= nowMs))
		return partsAround("talk.account.chosen", "name", name);
	if (resetsAtMs === undefined) return partsAround("talk.account.left", "name", name, { left });
	const time = timeUntilIn(currentLanguage(), resetsAtMs, nowMs);
	return partsAround("talk.account.week", "name", name, { left, time });
}
