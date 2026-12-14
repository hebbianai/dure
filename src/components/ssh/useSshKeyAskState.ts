// The corner key card's store-wiring point (cluster wiring hook): the SSH
// Hosts the app lists, which a card stands for, and the Agents that ask.
import { useMemo } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { hostsFiledUnder } from "@/lib/ssh/sshKeyAsks";
import { useSshKeyAsker } from "@/lib/ssh/sshKeyCardState";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

export function useSshKeyAskHosts() {
	return useStore((state) => state.sshHosts);
}

/** The name of the Agent that asked about `fingerprint` for the Host
 *  `hostId`, while the app lists it. */
export function useSshKeyAskerName(
	hostId: string,
	fingerprint: string,
): string | undefined {
	const agentId = useSshKeyAsker(hostId, fingerprint);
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
