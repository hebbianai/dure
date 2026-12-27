import { currentLang, t } from "@/lib/i18n";
import { workedDurationIn } from "@/lib/ui/compactDuration";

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
 * language: "45 sec", "2 min 5 sec", "1 hr 2 min" in English. Input is
 * milliseconds from backend timestamps, never invented. */
export function formatWorkedDuration(ms: number): string {
	return workedDurationIn(currentLang(), ms);
}
