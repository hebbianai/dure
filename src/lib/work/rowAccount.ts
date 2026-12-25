// What a Work list row names of its agent's account (#3901). A row names
// none by default: the account is in the row's hover card and in About. It
// shows only while the account is what holds the agent: a switch of it
// waits or failed, it is signed out, or it is at its usage limit. Each fact
// is one the agent's other rows and its account control already read, in
// their words; none is derived again here.
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import {
	type AgentRecoveryNote,
	agentRecoveryNote,
} from "@/lib/agents/agentRowModel";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { credentialSwitcherLabel } from "@/lib/agents/credentialSwitcherLabel";
import { t } from "@/lib/i18n";
import type { DeferredCredentialSwitchIntentV1 } from "@/types";

/** The label of the account an agent runs on: its login's, as `label`
 * names it; "Default" for its provider's own login; none for an agent that
 * recorded neither, since unknown is not the default. */
export function agentAccountLabel(
	agent: Parameters<typeof agentCredentialReferenceId>[0],
	label: (referenceId: string) => string,
): string | undefined {
	const reference = agentCredentialReferenceId(agent);
	if (reference !== undefined) return label(reference);
	return agent.executionProfile?.kind === "provider_default"
		? t("common.default")
		: undefined;
}

export interface RowAccount {
	/** The account's label; "→ Work" for the account a queued switch moves
	 * the agent to, as its account control shows it. */
	readonly text: string;
	/** The whole of it in words, for a tooltip and a screen reader. */
	readonly why: string;
	/** Only the person can move it on: it is signed out, a limit nothing
	 * continues stopped it, or its switch failed. A wait or a switch that
	 * goes on by itself needs no one, and its row stays quiet. */
	readonly acts: boolean;
}

interface RowAccountFacts {
	/** The agent's display state, as its mark shows it. */
	readonly state?: AgentDisplayState;
	/** Its provider exited at its sign-in screen (`NeedsPerson.signIn`). */
	readonly signInExit?: boolean;
	/** What its backend's recovery last reported for it. */
	readonly recovery: Omit<AgentRecoveryNote, "heldAccount">;
	/** The switch its account control draws as queued
	 * (`pendingAccountSwitch`). */
	readonly queuedSwitch?: Pick<
		DeferredCredentialSwitchIntentV1,
		"targetCredentialId" | "lastError"
	>;
	/** The label of the account it runs on (`agentAccountLabel`). */
	readonly current?: string;
	/** The label of another login where it runs. */
	label(referenceId: string): string;
	/** What recovery does by itself, as every list of agents words it
	 * (`agentRecoveryText`). */
	recoveryText(note: AgentRecoveryNote): string | undefined;
}

/** What the row names, or undefined for a row that names no account. A
 * queued switch comes first, in its account control's words
 * (`credentialSwitcherLabel`): it says where the agent goes, whatever is
 * wrong with the account it leaves. */
export function rowAccount({
	state,
	signInExit,
	recovery,
	queuedSwitch,
	current,
	label,
	recoveryText,
}: RowAccountFacts): RowAccount | undefined {
	if (queuedSwitch) {
		const target = queuedSwitch.targetCredentialId;
		const said = credentialSwitcherLabel({
			switching: false,
			pending: queuedSwitch,
			accounts: target === null ? [] : [{ id: target, name: label(target) }],
			restingDescription: "",
		});
		// A switch that failed names no target: the agent stays where it is.
		const text = said.account ?? current ?? said.status;
		return text === undefined
			? undefined
			: { text, why: said.description, acts: said.state === "error" };
	}
	if (current === undefined) return undefined;
	if (state === "signedOut" || signInExit) {
		return {
			text: current,
			why: `${current} · ${t("agents.status.signedOut")}`,
			acts: true,
		};
	}
	const note = agentRecoveryNote(
		{ ...recovery, heldAccount: current },
		state,
		false,
	);
	const reason = recoveryText(note);
	if (reason === undefined) return undefined;
	return {
		text: current,
		// A wait kept on its account names the account in its own words.
		why: note.heldReason ? reason : `${current} · ${reason}`,
		acts: note.limitResetsAtMs !== undefined,
	};
}
