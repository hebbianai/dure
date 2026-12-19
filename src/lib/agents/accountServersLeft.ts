// The account an agent has left, for the servers that stayed there (#2557).
// Before a switch by hand the menu says which stay. This is for a switch Dure
// made by itself at a usage limit, or somebody made elsewhere, and for a copy
// that failed. Kept by this window while it is open: closing the line, or the
// app, ends it.
import { create } from "zustand";
import type { ServersNotCopied } from "@/lib/agents/accountServers";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { useStore } from "@/store";

interface AccountLeft {
	readonly from: string;
	readonly to: string;
	/** Servers chosen for the copy that didn't get there. */
	readonly notCopied: readonly ServersNotCopied[];
}

interface AccountServersLeftState {
	readonly byAgent: Readonly<Record<string, AccountLeft>>;
	readonly set: (agentId: string, left: AccountLeft | undefined) => void;
}

export const useAccountServersLeft = create<AccountServersLeftState>()(
	(set) => ({
		byAgent: {},
		set: (agentId, left) =>
			set(({ byAgent }) => {
				const { [agentId]: _, ...others } = byAgent;
				return { byAgent: left ? { ...others, [agentId]: left } : others };
			}),
	}),
);

/** Switches a person made in the menu, by agent: they were shown what stays. */
const byHand = new Map<string, string | null>();

/** Call before such a switch is asked for, and without one when it failed or
 * was cancelled. */
export function noteSwitchByHand(agentId: string, to?: string | null): void {
	if (to === undefined) byHand.delete(agentId);
	else byHand.set(agentId, to);
}

/** Records each switch nobody made in this window's menu. */
export function installAccountServersLeft(): () => void {
	return useStore.subscribe((state, previous) => {
		if (state.agents === previous.agents) return;
		const before = new Map(previous.agents.map((agent) => [agent.id, agent]));
		for (const agent of state.agents) {
			const was = before.get(agent.id);
			if (!was || was === agent) continue;
			const from = agentCredentialReferenceId(was);
			const to = agentCredentialReferenceId(agent);
			if (from === to) continue;
			const chosen = byHand.get(agent.id);
			byHand.delete(agent.id);
			if (chosen === (to ?? null)) continue;
			useAccountServersLeft
				.getState()
				.set(agent.id, from && to ? { from, to, notCopied: [] } : undefined);
		}
	});
}
