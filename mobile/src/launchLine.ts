import type { TimelineRow } from "@/lib/team/timelineRows";
import { timeUntilIn } from "@/lib/ui/compactDuration";
import type { LogRow } from "./chatFrame";
import { element } from "./dom";
import type { Launch } from "./homeListing";
import { currentLanguage } from "./i18n";
import type { LaunchNotice } from "./newAgent";
import { drawParts, partsAround, type TextPart } from "./textParts";

/** Which account a new agent got when the person picked none, and why. */
function launchLine({ reason, name = "", leftPercent: left, resetsAtMs }: LaunchNotice, nowMs: number): TextPart[] {
	// Once the week has ended, its numbers say nothing any more.
	if (reason !== "first" || left === undefined || (resetsAtMs !== undefined && resetsAtMs <= nowMs))
		return partsAround("talk.account.chosen", "name", name);
	if (resetsAtMs === undefined) return partsAround("talk.account.left", "name", name, { left });
	const time = timeUntilIn(currentLanguage(), resetsAtMs, nowMs);
	return partsAround("talk.account.week", "name", name, { left, time });
}

/** Dure's own words about the start, so not the person's: a line of their own under the message. */
export function launchRow(item: TimelineRow, launch: Launch | undefined, nowMs: number): LogRow | undefined {
	if (!launch || item.kind !== "message" || item.message.seq !== launch.seq || item.message.deletedAtMs !== undefined)
		return undefined;
	const parts = launchLine(launch.notice, nowMs);
	return {
		key: `launch:${JSON.stringify(parts)}`,
		draw: () => {
			const line = element("p", "talk__line");
			line.append(...drawParts(parts));
			return line;
		},
	};
}
