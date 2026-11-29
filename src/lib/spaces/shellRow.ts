// How a plain shell row presents itself wherever it is listed: the Spaces
// row, the Work view's row and detail, and the path of an agent it started.
// A shell has no Agent record, so its title and mark come from its pane's
// facts alone.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { pathBasename } from "@/lib/files/paths";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";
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

/** What a plain shell pane's mark is read from: the provider found in its
 * session, the Host's state for it, and the Hmux Sessions the Host lists as
 * ended, by metadata key (createSpacesSessionMetadataSelector). */
export type ShellMarkFacts = Pick<
	AppState,
	"sessionAgentPin" | "sessionAgent" | "sessionAgentRuntimeState"
> & {
	readonly endedSessions: Readonly<Record<string, true>>;
};

/** The state a plain shell pane's mark shows, from the status table every
 * row draws from: hollow once the Host lists its Hmux Session as ended,
 * whatever was last reported, else the Host's state for the provider running
 * in it, else the quiet mark of a session known only to be running. The
 * shell's row and the rest watch both read it, so the two never disagree on
 * whether a shell is at rest. */
export function shellPaneState(
	pane: Pick<SpacePane, "sessionId" | "hmuxIdentity">,
	facts: ShellMarkFacts,
): AgentDisplayState {
	const session = pane.hmuxIdentity;
	if (
		session &&
		facts.endedSessions[
			hmuxSessionMetadataKey(session.workspaceId, session.sessionId)
		]
	) {
		return "exited";
	}
	const reported = shellPaneProvider(pane.sessionId, facts)
		? sessionRuntimeDisplayState(facts.sessionAgentRuntimeState[pane.sessionId])
		: undefined;
	return reported ?? "waiting";
}
