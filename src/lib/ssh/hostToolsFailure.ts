import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";

const FAILURE = /host_tools_(unreachable|wrong|disk_full|not_kept): (?:.*? on this computer: (.+))?/;
const KEYS = {
	unreachable: "unreachable",
	wrong: "wrong",
	disk_full: "diskFull",
	not_kept: "notKept",
} as const;

/** The system's words without its number: the sentence around them ends with a
 *  period of its own. */
const reasonAlone = (text: string) => text.replace(/(?: \(os error \d+\))?\.?\s*$/, "");

/** Why a Host's tools could not be downloaded and what to do, when that is
 *  what `error` reports (`src-tauri/src/host_tools.rs`, #4117). */
export function hostToolsFailure(error: unknown): { message: string; step: string } | undefined {
	const found = FAILURE.exec(errorMessage(error));
	if (!found) return undefined;
	const key = KEYS[found[1] as keyof typeof KEYS];
	const reason = reasonAlone(found[2] ?? "");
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

/** What the Host's row says when setting its tools up there failed for anything
 *  but the download: `host` can't be reached, or the reason without its codes. */
export function hostToolsNotSetUp(error: unknown, host: string): string {
	const said = errorMessage(error).replace(/^(?:[a-z\d]+(?:_[a-z\d]+)+: )+/, "");
	const unreached = /could not reach .+ over SSH: (.+)/.exec(said);
	return unreached
		? t("ssh.hostTools.hostUnreachable", { host, reason: reasonAlone(unreached[1]) })
		: t("ssh.hostTools.notSetUp", { host, reason: reasonAlone(said) });
}
