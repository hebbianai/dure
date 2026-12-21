import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";

/** Pretty-prints an opaque provider payload for a disclosure body; a payload
 * that cannot serialize degrades to the localized opaque-value notice instead
 * of throwing mid-render. */
export function opaqueJsonText(value: unknown): string {
	try {
		return JSON.stringify(value, null, 2);
	} catch {
		return t("agents.chat.opaqueValue");
	}
}

/** Formats a real worked-duration span for the turn footer, in the reader's
 * language: "45s", "2m 05s", "1h 02m" in English. Input is milliseconds from
 * backend timestamps, never invented. */
export function formatWorkedDuration(ms: number): string {
	const totalSeconds = Math.round(ms / 1000);
	if (totalSeconds < 60) return compactDuration([[totalSeconds, "second"]]);
	const minutes = Math.floor(totalSeconds / 60);
	if (minutes < 60) return compactDuration([[minutes, "minute"], [totalSeconds % 60, "second"]], true);
	return compactDuration([[Math.floor(minutes / 60), "hour"], [minutes % 60, "minute"]], true);
}
