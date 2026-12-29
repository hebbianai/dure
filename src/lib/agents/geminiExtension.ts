import { useEffect, useState } from "react";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialReferenceId, loginAccount } from "@/lib/agents/agentLaunchCredential";
import { directoryName, registeredLoginDirectory } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { resolveDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import { type GeminiExtensions, type GeminiHome, geminiExtensions } from "@/lib/ipc/geminiExtension";
import { shellQuote } from "@/lib/platform/shell";
import { useStore } from "@/store";
import type { Agent, SshHostConfig } from "@/types";

export const GEMINI_PROVIDER = "gemini";

// Work, panes and Settings share a read. A newer read or an installer exit
// supersedes an outstanding probe. Only the backend remembers dismissals.
const reads = new Map<string, ReturnType<typeof geminiExtensions>>();
type Snapshot = GeminiExtensions | undefined;
type Update = Snapshot | ((current: Snapshot) => Snapshot);
const listeners = new Set<(profile: string, next: Update) => void>();

function publish(profile: string, next: Update) {
	reads.delete(profile);
	for (const listener of listeners) listener(profile, next);
}

export function refreshGeminiExtensions(profile: string, dismissal?: { snapshot: GeminiExtensions; key: string }) {
	if (!dismissal && reads.has(profile)) return;
	const pending = geminiExtensions(profile, dismissal?.snapshot.authority, dismissal?.key);
	reads.set(profile, pending);
	void pending.catch(() => undefined).then((next) => {
		if (reads.get(profile) === pending) publish(profile, next);
	});
}

export function useGeminiExtensions(profile?: string) {
	const [snapshot, set] = useState<GeminiExtensions>();
	useEffect(() => {
		if (!profile) return;
		const receive = (id: string, next: Update) => {
			if (id === profile) set(next);
		};
		const read = () => refreshGeminiExtensions(profile);
		listeners.add(receive);
		read();
		window.addEventListener("focus", read);
		return () => {
			listeners.delete(receive);
			window.removeEventListener("focus", read);
		};
	}, [profile]);
	return snapshot?.authority.profileId === profile ? snapshot : undefined;
}

export function dismissGeminiExtension(snapshot: GeminiExtensions, key: string) {
	refreshGeminiExtensions(snapshot.authority.profileId, { snapshot, key });
}

export function useGeminiAgentHome(snapshot: GeminiExtensions | undefined, agent: Agent) {
	const accounts = useStore((state) => state.accounts);
	if (!snapshot) return;
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.source !== snapshot.authority.target.source ||
		managedBackendProfileId(agent) !== snapshot.authority.profileId) return;
	const reference = agentCredentialReferenceId(agent);
	const remote = agent.executionProfile?.kind !== "provider_default" && binding.source === "ssh" && binding.credentialProfileDirectory;
	const account = reference && binding.source === "local" && loginAccount(GEMINI_PROVIDER, reference, accounts, false);
	const directory = remote ? directoryName({ dir: remote }) : account ? directoryName(account)
		: reference ? registeredLoginDirectory(GEMINI_PROVIDER, reference) : null;
	return snapshot.homes.find((row) => !row.dismissed && row.directory === directory);
}

export function useGeminiServer(snapshot?: GeminiExtensions) {
	const hosts = useStore((state) => state.sshHosts);
	if (!snapshot) return null;
	const { authority } = snapshot;
	if (authority.target.source === "local") return undefined;
	try {
		return resolveDureBackendSshHost(authority, hosts, (code) => { throw new Error(code); });
	} catch {
		return null;
	}
}

export function geminiInstall(snapshot: GeminiExtensions, row: GeminiHome, host?: SshHostConfig) {
	const { authority, source } = snapshot;
	// Replace the interactive shell too on older Hosts so the terminal reports
	// Gemini's exit status, even when the person declines or cancels.
	const command = `exec env GEMINI_CLI_HOME=${shellQuote(row.home)} gemini extensions install ${shellQuote(source)}`;
	const target = {
		label: host ? t("agents.geminiExtension.serverTitle", { server: host.name }) : t("agents.geminiExtension.title"),
		action: host ? { kind: "host_terminal" as const, host, commandLine: command }
			: { kind: "command" as const, command },
	};
	return {
		target,
		confirm: async () => {
			const next = await geminiExtensions(authority.profileId, authority);
			if (next?.source === source && next.homes.some(({ key, home }) => key === row.key && home === row.home)) return target;
			publish(authority.profileId, next);
		},
		installed: () => publish(authority.profileId, (current) => current && current.authority.revision === authority.revision
			? { ...current, homes: current.homes.filter(({ key }) => key !== row.key) } : current),
	};
}
