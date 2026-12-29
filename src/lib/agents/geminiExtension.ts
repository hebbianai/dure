import { useEffect, useState, useSyncExternalStore } from "react";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialReferenceId, loginAccount } from "@/lib/agents/agentLaunchCredential";
import { directoryName, registeredLoginDirectory } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { resolveDureBackendSshHost, sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { type GeminiExtensions, type GeminiHome, geminiExtensions } from "@/lib/ipc/geminiExtension";
import { shellQuote } from "@/lib/platform/shell";
import { useStore } from "@/store";
import type { Agent, SshHostConfig } from "@/types";

export const GEMINI_PROVIDER = "gemini";

// Work, panes and Settings share a read. A newer read or an installer exit
// supersedes an outstanding probe. Only the backend remembers dismissals.
const FOCUS_COOLDOWN_MS = 2 * 60 * 1000;
const reads = new Map<string, ReturnType<typeof geminiExtensions>>();
const snapshots = new Map<string, GeminiExtensions>();
const lastReadAt = new Map<string, number>();
const listeners = new Set<() => void>();

export function resetGeminiExtensionsForTest() {
	reads.clear();
	snapshots.clear();
	lastReadAt.clear();
}

function subscribe(listener: () => void) {
	listeners.add(listener);
	return () => { listeners.delete(listener); };
}

// Only a fresh answer can verify an install. A timeout leaves the previous
// reading available to mounted views and to a conversation opened again.
async function readExtensions(profile: string, authority?: GeminiExtensions["authority"], dismiss?: string) {
	const pending = geminiExtensions(profile, authority, dismiss);
	reads.set(profile, pending);
	try {
		const next = await pending;
		if (reads.get(profile) !== pending) return;
		lastReadAt.set(profile, Date.now());
		if (!next) return;
		snapshots.set(profile, next);
		for (const listener of listeners) listener();
		return next;
	} finally {
		if (reads.get(profile) === pending) reads.delete(profile);
	}
}

export function refreshGeminiExtensions(profile: string, dismissal?: { snapshot: GeminiExtensions; key: string }) {
	if (!dismissal && reads.has(profile)) return;
	void readExtensions(profile, dismissal?.snapshot.authority, dismissal?.key).catch(() => {});
}

export function useGeminiExtensions(profile?: string) {
	const snapshot = useSyncExternalStore(subscribe, () => profile ? snapshots.get(profile) : undefined);
	useEffect(() => {
		if (!profile) return;
		const read = () => refreshGeminiExtensions(profile);
		const onFocus = () => {
			const previous = lastReadAt.get(profile);
			if (previous !== undefined && Date.now() - previous < FOCUS_COOLDOWN_MS) return;
			read();
		};
		read();
		window.addEventListener("focus", onFocus);
		return () => window.removeEventListener("focus", onFocus);
	}, [profile]);
	return snapshot;
}

export function useGeminiInstallation(snapshot?: GeminiExtensions) {
	const [done, setDone] = useState<{ authority: GeminiExtensions["authority"]; key: string }>();
	const installed = !!done && !!snapshot && sameDureBackendRouteAuthority(done.authority, snapshot.authority)
		&& !snapshot.homes.some(({ key }) => key === done.key);
	if (done && !installed) setDone(undefined);
	return { installed, onInstalled: (key: string) => snapshot && setDone({ authority: snapshot.authority, key }) };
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
		verify: async () => {
			const next = await readExtensions(authority.profileId, authority);
			return next?.source === source && !next.homes.some(({ key }) => key === row.key);
		},
		label: host ? t("agents.geminiExtension.serverTitle", { server: host.name }) : t("agents.geminiExtension.title"),
		action: host ? { kind: "host_terminal" as const, host, commandLine: command }
			: { kind: "command" as const, command },
	};
	return {
		target,
		confirm: async () => {
			const next = await readExtensions(authority.profileId, authority);
			if (next?.source === source && next.homes.some(({ key, home }) => key === row.key && home === row.home)) return target;
		},
	};
}
