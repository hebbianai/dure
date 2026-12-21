// How a plain shell row presents itself wherever it is listed: the Spaces
// row, the Work view's row and detail, and the path of an agent it started.
// A shell has no Agent record, so its title and mark come from its pane's
// facts alone.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { pathBasename } from "@/lib/files/paths";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { runningProvider } from "@/lib/sessions/runtime/runningProvider";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";
import type { SpacePane } from "@/lib/spaces/spacesPaneProjection";
import type { AppState } from "@/store";
import { PROVIDERS, type Provider } from "@/types";

/** What a plain shell pane's row reads from its terminal session. */
export interface ShellPaneSession {
	/** Its folder, the live one before the pane's saved one. */
	readonly cwd: string;
	/** The provider running in it. */
	readonly provider: Provider | null;
}

/** The session facts of a plain shell pane, read the same way for every
 * surface that names it. */
export function shellPaneSession(
	pane: Pick<SpacePane, "sessionId" | "cwd">,
	state: Pick<AppState, "sessionCwd" | "sessionAgent">,
): ShellPaneSession {
	const id = pane.sessionId;
	return {
		cwd: state.sessionCwd[id] || pane.cwd || "",
		provider: runningProvider(id, state),
	};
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

/** What a plain shell pane's mark is read from: the provider found in its
 * session, the Host's state for it, and the Hmux Sessions the Host lists as
 * ended, by metadata key (createSpacesSessionMetadataSelector). */
export type ShellMarkFacts = Pick<
	AppState,
	"sessionAgent" | "sessionAgentRuntimeState"
> & {
	readonly endedSessions: Readonly<Record<string, true>>;
};

/** What a plain shell pane's mark shows and whether anything reported it.
 * A plain shell known only to be running draws the quiet `waiting` dot with
 * `reported: false` so a card never claims it is "Waiting for response". */
export interface ShellPaneMark {
	readonly state: AgentDisplayState;
	readonly reported: boolean;
}

/** The state a plain shell pane's mark shows, and whether the Host reported
 * it: hollow once the Host lists its Hmux Session as ended, whatever was last
 * reported, else the Host's state for the provider running in it, else the
 * quiet mark of a session known only to be running (`reported: false`). */
export function shellPaneMark(
	pane: Pick<SpacePane, "sessionId" | "hmuxIdentity">,
	facts: ShellMarkFacts,
): ShellPaneMark {
	const session = pane.hmuxIdentity;
	if (
		session &&
		facts.endedSessions[
			hmuxSessionMetadataKey(session.workspaceId, session.sessionId)
		]
	) {
		return { state: "exited", reported: true };
	}
	const reported = runningProvider(pane.sessionId, facts)
		? sessionRuntimeDisplayState(facts.sessionAgentRuntimeState[pane.sessionId])
		: undefined;
	return reported
		? { state: reported, reported: true }
		: { state: "waiting", reported: false };
}

/** The state a plain shell pane's mark shows, from the status table every
 * row draws from. The shell's row and the rest watch both read it, so the two
 * never disagree on whether a shell is at rest. */
export function shellPaneState(
	pane: Pick<SpacePane, "sessionId" | "hmuxIdentity">,
	facts: ShellMarkFacts,
): AgentDisplayState {
	return shellPaneMark(pane, facts).state;
}
