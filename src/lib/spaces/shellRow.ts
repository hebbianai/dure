// How a plain shell row presents itself wherever it is listed: the Spaces
// row, the Work view's row and detail, and the path of an agent it started.
// A shell has no Agent record, so its title and mark come from its pane's
// facts alone.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { pathBasename } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";

/** What a plain shell row is named by. */
export interface ShellRowTitleFacts {
	/** The SSH target, when the shell runs ssh to another machine. */
	readonly sshTarget?: string;
	/** The provider found running in it. */
	readonly provider: Provider | null;
	readonly cwd: string;
}

/** A plain shell row's title: the SSH target, else the provider found in
 * it, else its folder, else "shell". */
export function shellRowTitle({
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
