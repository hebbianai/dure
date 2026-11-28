// How a plain shell row presents itself wherever it is listed: the Spaces
// row, the Work view's row and detail, and the path of an agent it started.
// A shell has no Agent record, so its title and mark come from its pane's
// facts alone.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { pathBasename } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import type { SpacePane } from "@/lib/spaces/spacesPaneProjection";
import type { TerminalExecutionLocation } from "@/lib/terminal/terminalExecutionLocation";
import { getTerminalExecutionLocation } from "@/lib/terminal/terminalExecutionLocationStore";
import type { AppState } from "@/store";
import { PROVIDERS, type Provider } from "@/types";

/** What a plain shell pane's row reads from its terminal session. */
export interface ShellPaneSession {
	/** Where a terminal pane's shell runs; none for an SSH pane. */
	readonly executionLocation?: TerminalExecutionLocation;
	/** The SSH session a terminal pane's shell runs, when it does. */
	readonly nestedSsh?: Extract<TerminalExecutionLocation, { kind: "ssh" }>;
	/** Its folder; none while the shell runs ssh to another machine. */
	readonly cwd: string;
	/** The provider found running in it, a pinned one first. */
	readonly provider: Provider | null;
}

/** The session facts of a plain shell pane, read the same way for every
 * surface that names it. Readers that render it subscribe to the terminal
 * execution locations, as the location is not store state. */
export function shellPaneSession(
	pane: Pick<SpacePane, "sessionId" | "cwd"> & {
		readonly kind: "term" | "ssh";
	},
	state: Pick<AppState, "sessionCwd" | "sessionAgentPin" | "sessionAgent">,
): ShellPaneSession {
	const id = pane.sessionId;
	const executionLocation =
		pane.kind === "term" ? getTerminalExecutionLocation(id) : undefined;
	const nestedSsh =
		executionLocation?.kind === "ssh" ? executionLocation : undefined;
	return {
		...(executionLocation ? { executionLocation } : {}),
		...(nestedSsh ? { nestedSsh } : {}),
		cwd: nestedSsh ? "" : state.sessionCwd[id] || pane.cwd || "",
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

/** A plain shell pane's title, from its session facts. */
export function shellPaneTitle({ nestedSsh, provider, cwd }: ShellPaneSession) {
	return shellRowTitle({ sshTarget: nestedSsh?.target, provider, cwd });
}

/** What a plain shell row is named by. */
interface ShellRowTitleFacts {
	/** The SSH target, when the shell runs ssh to another machine. */
	readonly sshTarget?: string;
	/** The provider found running in it. */
	readonly provider: Provider | null;
	readonly cwd: string;
}

/** A plain shell row's title: the SSH target, else the provider found in
 * it, else its folder, else "shell". */
function shellRowTitle({
	sshTarget,
	provider,
	cwd,
}: ShellRowTitleFacts): string {
	return (
		sshTarget ||
		(provider ? PROVIDERS[provider].label : "") ||
		pathBasename(cwd) ||
		t("spaces.session.shell")
	);
}

/** What a plain shell row's mark is drawn from. */
export interface ShellRowMarkFacts {
	/** The Host's state for the provider running in it; none while nothing
	 * the Host reports on runs there. */
	readonly displayState?: AgentDisplayState;
	/** Whether the Host lists the shell's own session as ended. */
	readonly sessionEnded?: boolean;
}

/** A plain shell row's mark, from the status table every row draws from. */
export interface ShellRowMark {
	readonly state: AgentDisplayState;
	/** Whether anything reported that state. The quiet mark of a session
	 * known only to be running is drawn but never named: a plain shell is
	 * not waiting for a response. */
	readonly reported: boolean;
}

/** Hollow once its session ended, else the Host's state for what runs in
 * it, else the quiet mark. */
export function shellRowMark({
	displayState,
	sessionEnded,
}: ShellRowMarkFacts): ShellRowMark {
	if (sessionEnded) return { state: "exited", reported: true };
	return displayState
		? { state: displayState, reported: true }
		: { state: "waiting", reported: false };
}
