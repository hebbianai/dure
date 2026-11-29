// How a plain shell row presents itself wherever it is listed: the Spaces
// row, the Work view's row and detail, and the path of an agent it started.
// A shell has no Agent record, so its title and mark come from its pane's
// facts alone.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { pathBasename } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import type { SpacePane } from "@/lib/spaces/spacesPaneProjection";
import type { AppState } from "@/store";
import { PROVIDERS, type Provider } from "@/types";

/** What a plain shell pane's row reads from its terminal session. */
export interface ShellPaneSession {
	/** Its folder, the live one before the pane's saved one. */
	readonly cwd: string;
	/** The provider found running in it, a pinned one first. */
	readonly provider: Provider | null;
}

/** The session facts of a plain shell pane, read the same way for every
 * surface that names it. */
export function shellPaneSession(
	pane: Pick<SpacePane, "sessionId" | "cwd">,
	state: Pick<AppState, "sessionCwd" | "sessionAgentPin" | "sessionAgent">,
): ShellPaneSession {
	const id = pane.sessionId;
	return {
		cwd: state.sessionCwd[id] || pane.cwd || "",
		provider: shellPaneProvider(id, state),
	};
}

/** The provider found running in a plain shell pane's session, a pinned
 * one first. */
export function shellPaneProvider(
	sessionId: string,
	state: Pick<AppState, "sessionAgentPin" | "sessionAgent">,
): Provider | null {
	return state.sessionAgentPin[sessionId] ?? state.sessionAgent[sessionId] ?? null;
}

/** A plain shell pane's title, from its session facts: the provider found
 * in it, else its folder, else "shell". */
export function shellPaneTitle({ provider, cwd }: ShellPaneSession): string {
	return (
		(provider ? PROVIDERS[provider].label : "") ||
		pathBasename(cwd) ||
		t("spaces.session.shell")
	);
}

/** What a plain shell row's mark is drawn from. */
export interface ShellRowStateFacts {
	/** The Host's state for the provider running in it; none while nothing
	 * the Host reports on runs there. */
	readonly displayState?: AgentDisplayState;
	/** Whether the Host lists the shell's own session as ended. */
	readonly sessionEnded?: boolean;
}

/** The state a plain shell row's mark shows, from the status table every
 * row draws from: hollow once its session ended, else the Host's state for
 * what runs in it, else the quiet mark of a session known only to be
 * running. */
export function shellRowState({
	displayState,
	sessionEnded,
}: ShellRowStateFacts): AgentDisplayState {
	if (sessionEnded) return "exited";
	return displayState ?? "waiting";
}
