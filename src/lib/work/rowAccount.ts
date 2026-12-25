// Whether a Work list row names its agent's account, and why (#3901). A row
// names none by default: the account is in the row's hover card and in
// About. It shows only while the person must act on it: a switch of the
// account waits, it is signed out, or it is at its usage limit. Each fact is
// one the agent's other rows already read; none is derived again here.
import {
	type AgentRecoveryNote,
	agentRecoveryNote,
} from "@/lib/agents/agentRowModel";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

export interface RowAccountNeed {
	readonly kind: "switch" | "signed_out" | "limit";
	/** The login a queued switch moves the agent to; `null` for its
	 * provider's own. Absent for every other need. */
	readonly target?: string | null;
	/** What its backend's recovery does about the account, as every list of
	 * agents words it (`agentRecoveryText`). */
	readonly note?: AgentRecoveryNote;
}

export interface RowAccountFacts {
	/** The agent's display state, as its mark shows it. */
	readonly state?: AgentDisplayState;
	/** Its provider exited at its sign-in screen (`NeedsPerson.signIn`). */
	readonly signInExit?: boolean;
	/** What its backend's recovery last reported for it. */
	readonly recovery: AgentRecoveryNote;
	/** The switch its account control draws as queued
	 * (`pendingAccountSwitch`). */
	readonly queuedSwitch?: { readonly targetCredentialId: string | null };
}

/** Why the row names the account, or undefined for a row that names none. A
 * queued switch comes first: it says where the agent goes, whatever is wrong
 * with the account it leaves. */
export function rowAccountNeed({
	state,
	signInExit,
	recovery,
	queuedSwitch,
}: RowAccountFacts): RowAccountNeed | undefined {
	if (queuedSwitch) {
		return { kind: "switch", target: queuedSwitch.targetCredentialId };
	}
	if (state === "signedOut" || signInExit) return { kind: "signed_out" };
	const note = agentRecoveryNote(recovery, state, false);
	if (note.switchingAccount) return { kind: "switch", note };
	return note.limitResetsAtMs !== undefined || note.continuesAtMs !== undefined
		? { kind: "limit", note }
		: undefined;
}
