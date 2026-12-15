// The corner key card's store-wiring point (cluster wiring hook): the SSH
// Hosts the app lists, which a card stands for, and the Agents that ask.
import { useEffect, useMemo } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { type SshKeyAsk, sshHostKeyAskHosts } from "@/lib/ipc";
import { keyAskHostsForPhones } from "@/lib/ssh/sshKeyAskPhones";
import { hostsFiledUnder } from "@/lib/ssh/sshKeyAsks";
import {
	sshKeyAskerOf,
	useSshKeyAsker,
	useSshKeyAskersChanged,
} from "@/lib/ssh/sshKeyCardState";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

export function useSshKeyAskHosts() {
	return useStore((state) => state.sshHosts);
}

/** The name of the Agent that asked on the card `ask`, while the app lists
 *  it. */
export function useSshKeyAskerName(ask: {
	hostId: string;
	fingerprint: string;
	since: string;
}): string | undefined {
	const agentId = useSshKeyAsker(ask);
	return useStore((state) => {
		const agent = agentId && state.agents.find((candidate) => candidate.id === agentId);
		return agent ? agentDisplayName(agent) : undefined;
	});
}

/** The one Host this app lists whose key is filed under `name`, the
 *  known_hosts name a refused connection names; none where no Host, or more
 *  than one, is. */
export function useSshHostFiledUnder(
	name: string | undefined,
): SshHostConfig | undefined {
	const hosts = useStore((state) => state.sshHosts);
	return useMemo(() => {
		if (!name) return undefined;
		const filed = hostsFiledUnder(hosts, name);
		return filed.length === 1 ? filed[0] : undefined;
	}, [hosts, name]);
}

/** Tells the app every Host whose key waits on the person in `waiting`, for
 *  their own paired phones, each time that changes. Only the main window
 *  calls it. An app that serves no phones, such as the Windows build, has no
 *  such command, and nothing more is said. */
export function usePublishSshKeyAskHosts(waiting: readonly SshKeyAsk[]): void {
	const hosts = useStore((state) => state.sshHosts);
	const agents = useStore((state) => state.agents);
	const askersChanged = useSshKeyAskersChanged();
	const described = useMemo(() => {
		const askerName = (ask: SshKeyAsk) => {
			const agentId = sshKeyAskerOf(ask);
			const agent = agentId && agents.find((candidate) => candidate.id === agentId);
			return agent ? agentDisplayName(agent) : undefined;
		};
		return JSON.stringify(keyAskHostsForPhones(waiting, hosts, askerName));
		// `askersChanged`: a newly noted asker names the same cards anew.
	}, [waiting, hosts, agents, askersChanged]);
	useEffect(() => {
		sshHostKeyAskHosts(JSON.parse(described)).catch(() => {});
	}, [described]);
}
