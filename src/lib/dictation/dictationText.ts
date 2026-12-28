import { t } from "@/lib/i18n";
import { openPrivacyPane } from "@/lib/ipc/system";
import type { ToastAction } from "@/lib/toast";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { DictationStatus } from "@/lib/dictation/dictationProvider";

/** The draft with what was said at its end: on the same line after a space,
 * or straight after a line break or an empty draft. */
export function withDictation(draft: string, said: string): string {
	const text = said.trim();
	if (!text) return draft;
	if (!draft || /\s$/.test(draft)) return draft + text;
	return `${draft} ${text}`;
}

/** How far the model's download is, 0 to 100. The last percent waits for the
 * file to be checked. */
export function downloadPercent(status: Pick<DictationStatus, "modelBytes" | "receivedBytes">): number {
	if (!(status.modelBytes > 0)) return 0;
	return Math.min(99, Math.max(0, Math.floor((status.receivedBytes / status.modelBytes) * 100)));
}

/** A model's length as a person reads it: "547 MB" or "1.0 GB". */
export function modelSize(bytes: number): string {
	const gib = 1024 * 1024 * 1024;
	if (bytes >= gib) return `${(bytes / gib).toFixed(1)} GB`;
	return `${Math.round(bytes / (1024 * 1024))} MB`;
}

/** What to tell the person for a code dictation failed with, and what they can
 * do about it from here. */
export function dictationFailure(
	code: unknown,
	platform = detectDesktopPlatform(),
): { text: string; action?: ToastAction } {
	switch (typeof code === "string" ? code : "") {
		case "microphone_needs_permission": {
			if (platform === "windows") return { text: t("agents.chat.dictation.failure.permissionWindows") };
			if (platform !== "macos") return { text: t("agents.chat.dictation.failure.microphone") };
			return {
				text: t("agents.chat.dictation.failure.permission"),
				action: {
					label: t("app.quickMessage.picture.openSystemSettings"),
					run: () => void openPrivacyPane("Privacy_Microphone").catch(() => undefined),
				},
			};
		}
		case "microphone_missing":
			return { text: t("agents.chat.dictation.failure.missing") };
		case "microphone_unavailable":
			return { text: t("agents.chat.dictation.failure.microphone") };
		case "recording_failed":
			return { text: t("agents.chat.dictation.failure.stopped") };
		case "engine_unsupported":
			return { text: t("agents.chat.dictation.failure.unsupported") };
		case "model_download_failed":
			return { text: t("agents.chat.dictation.failure.download") };
		case "download_in_progress":
			return { text: t("agents.chat.dictation.failure.downloadInProgress") };
		case "model_missing":
			return { text: t("agents.chat.dictation.failure.modelGone") };
		case "model_corrupt":
			return { text: t("agents.chat.dictation.failure.corrupt") };
		default:
			return { text: t("agents.chat.dictation.failure.reading") };
	}
}
