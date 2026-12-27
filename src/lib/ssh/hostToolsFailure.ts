import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";

const FAILURE = /host_tools_(unreachable|wrong|not_kept): /;
const KEYS = { unreachable: "unreachable", wrong: "wrong", not_kept: "notKept" } as const;

/** Why a Host's tools could not be downloaded and what to do, when that is
 *  what `error` reports (`src-tauri/src/host_tools.rs`, #4117). */
export function hostToolsFailure(error: unknown): { message: string; step: string } | undefined {
	const reason = FAILURE.exec(errorMessage(error))?.[1] as keyof typeof KEYS | undefined;
	return reason && {
		message: t(`ssh.hostTools.${KEYS[reason]}`),
		step: t(`ssh.hostTools.${KEYS[reason]}Step`),
	};
}

/** The same as one text, where a failure has only that. */
export function hostToolsSentence(error: unknown): string | undefined {
	const failure = hostToolsFailure(error);
	return failure && `${failure.message} ${failure.step}`;
}
