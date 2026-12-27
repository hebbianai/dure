import { useState } from "react";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import { currentBackendNotice } from "@/lib/agents/chat/nativeAgentInputFailure";
import { t } from "@/lib/i18n";
import { startCurrentBackend } from "@/lib/ipc/durePreviousBackend";
import { errorMessage } from "@/lib/payloadGuards";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import {
	previousBackendInTheWay,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";

type Start =
	| { readonly phase: "idle" }
	| { readonly phase: "starting" | "started"; readonly app: string }
	| {
			readonly phase: "refused";
			readonly app: string;
			/** Why it could not take over, as the CLI says it. */
			readonly refusal: string;
	  };

/** Starting this app's own backend in place of the older one this computer
 * runs (#1995), as a person asks for it where a send failed on that one.
 * `offered` is the release that can be started; once one is, it stays the one
 * spoken of, whatever is read of the backend meanwhile. */
export function useStartCurrentBackend(offered: string | undefined) {
	const [state, setState] = useState<Start>({ phase: "idle" });
	// An older backend that hung in its way: Settings says what to do.
	const inTheWay = usePreviousBackendStore(({ shown }) =>
		previousBackendInTheWay(shown),
	);
	// Another Chat or window may have asked for it.
	const starting =
		usePreviousBackendStore(({ shown }) => shown.startingCurrent) ||
		state.phase === "starting";
	const updatingData = usePreviousBackendStore(
		({ shown }) => shown.updatingData,
	);
	const app = state.phase === "idle" ? offered : state.app;
	const start = async () => {
		if (!app || starting) return;
		setState({ phase: "starting", app });
		try {
			await startCurrentBackend();
			setState({ phase: "started", app });
		} catch (error) {
			setState({ phase: "refused", app, refusal: errorMessage(error) });
		}
		recheckBackends();
	};
	const notice: ActionErrorPresentation | undefined =
		state.phase === "started"
			? currentBackendNotice(state.app)
			: state.phase === "refused"
				? {
						message: t("agents.nativeChat.error.startCurrentFailed", {
							app: state.app,
						}),
						cause: inTheWay
							? `${t("settings.backends.previous.heading")}.`
							: state.refusal,
					}
				: undefined;
	return {
		/** The release still to start; undefined where none is, or it runs. */
		app: state.phase === "started" ? undefined : app,
		starting,
		updatingData,
		started: state.phase === "started",
		/** What the start came to, in place of the failure it followed. */
		notice,
		inTheWay,
		start: () => void start(),
		/** Another send is under way: what the last start said is over. */
		reset: () => setState({ phase: "idle" }),
	};
}
