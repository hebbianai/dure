import { useState } from "react";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import { t } from "@/lib/i18n";
import { startCurrentBackend } from "@/lib/ipc/durePreviousBackend";
import { errorMessage } from "@/lib/payloadGuards";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import {
	previousBackendRuns,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";

/** Starting this app's own backend, release `app`, in place of the older one
 * this computer runs (#1995), as a person asks for it where a send failed on
 * that one. */
export function useStartCurrentBackend(
	app: string | undefined,
	onStarted: () => void,
) {
	const [state, setState] = useState<{
		readonly starting: boolean;
		/** Why the last try could not take over, as the CLI says it. */
		readonly refusal?: string;
	}>({ starting: false });
	// An older backend that hung in its way: Settings says what to do.
	const inTheWay = usePreviousBackendStore(({ shown }) =>
		previousBackendRuns(shown),
	);
	const start = async () => {
		setState({ starting: true });
		try {
			await startCurrentBackend();
			setState({ starting: false });
			onStarted();
		} catch (error) {
			setState({ starting: false, refusal: errorMessage(error) });
		}
		recheckBackends();
	};
	const failure: ActionErrorPresentation | undefined =
		app && state.refusal !== undefined
			? {
					message: t("agents.nativeChat.error.startCurrentFailed", { app }),
					cause: inTheWay
						? `${t("settings.backends.previous.heading")}.`
						: state.refusal,
				}
			: undefined;
	return {
		starting: state.starting,
		failure,
		inTheWay,
		start: () => void start(),
		/** Another send is under way: what the last try said is over. */
		reset: () => setState({ starting: false }),
	};
}
