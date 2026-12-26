import { t } from "@/lib/i18n";
import type { DictationStatus } from "@/lib/dictation/dictationProvider";

/** The draft with what was said at its end: on the same line after a space,
 * or straight after a line break or an empty draft. */
export function withDictation(draft: string, said: string): string {
	const text = said.trim();
	if (!text) return draft;
	if (!draft || /\s$/.test(draft)) return draft + text;
	return `${draft} ${text}`;
}

/** How far the model's download is, 0 to 100. The length is the publisher's
 * round figure, so the last percent waits for the file to be checked. */
export function downloadPercent(status: Pick<DictationStatus, "modelBytes" | "receivedBytes">): number {
	if (!(status.modelBytes > 0)) return 0;
	return Math.min(99, Math.max(0, Math.floor((status.receivedBytes / status.modelBytes) * 100)));
}

/** A model's length as a person reads it: "547 MB". */
export function modelSize(bytes: number): string {
	return `${Math.round(bytes / (1024 * 1024))} MB`;
}

/** What to tell the person for a code dictation failed with. */
export function dictationFailure(code: unknown): string {
	switch (typeof code === "string" ? code : "") {
		case "microphone_unavailable":
		case "recording_failed":
			return t("agents.chat.dictation.failure.microphone");
		case "model_download_failed":
			return t("agents.chat.dictation.failure.download");
		case "model_corrupt":
			return t("agents.chat.dictation.failure.corrupt");
		default:
			return t("agents.chat.dictation.failure.reading");
	}
}
