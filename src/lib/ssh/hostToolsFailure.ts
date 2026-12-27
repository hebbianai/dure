import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";

const FAILURE = /host_tools_(unreachable|wrong|disk_full|not_kept): (?:.*? on this computer: (.+))?/;
const KEYS = {
	unreachable: "unreachable",
	wrong: "wrong",
	disk_full: "diskFull",
	not_kept: "notKept",
} as const;

/** Why a Host's tools could not be downloaded and what to do, when that is
 *  what `error` reports (`src-tauri/src/host_tools.rs`, #4117). */
export function hostToolsFailure(error: unknown): { message: string; step: string } | undefined {
	const found = FAILURE.exec(errorMessage(error));
	if (!found) return undefined;
	const key = KEYS[found[1] as keyof typeof KEYS];
	// The system's words alone, without its number: the sentence around them ends
	// with a period of its own.
	const reason = (found[2] ?? "").replace(/(?: \(os error \d+\))?\.?\s*$/, "");
	return { message: t(`ssh.hostTools.${key}`, { reason }), step: t(`ssh.hostTools.${key}Step`) };
}

/** The same as one text, where a failure has only that. */
export function hostToolsSentence(error: unknown): string | undefined {
	const failure = hostToolsFailure(error);
	return failure && `${failure.message} ${failure.step}`;
}

/** `cause` in those words when that is what it reports, for a caller that only
 *  shows an error's message. */
export function hostToolsWorded(cause: unknown): unknown {
	const said = hostToolsSentence(cause);
	return said ? new Error(said) : cause;
}
