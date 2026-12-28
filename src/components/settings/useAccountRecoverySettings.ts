import { refreshBackendLogins, useBackendLoginRegistries, publishRecoverySettings } from "@/lib/agents/backendLoginRegistry";
import { useEffect, useMemo, useRef, useState } from "react";
import {
	backendProfileDisplayName,
	liveAgentsByLogin,
	observeRecoveryChoices,
	recoveryProviders,
} from "@/lib/agents/accountRecoveryOverview";
import type { RecoveryAccount } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import { accountChoices, loginDirectoryAmong } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient, type RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import {
	type DureBackendProfileChoice,
	type DureBackendProfileSummary,
	listDureBackendProfiles,
} from "@/lib/ipc/dureBackendProfiles";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { pendingLoginIds } from "@/lib/agents/accountProfilesStoreSlice";
import { changedGoOnLists } from "@/lib/agents/goOnByItself";
import { useStore } from "@/store";
import type { Provider } from "@/types";

interface AccountRecoveryInitialTarget {
	readonly backendId?: string;
	readonly provider?: Provider;
	readonly providers?: readonly Provider[];
}

export function useAccountRecoverySettings(initial?: AccountRecoveryInitialTarget) {
	const queued = useStore((state) => state.accountsToForget);
	const accounts = useStore((state) => state.accounts);
	const agents = useStore((state) => state.agents) ?? [];
	const agentActivity = useStore((state) => state.agentActivity) ?? {};
	const sshHosts = useStore((state) => state.sshHosts) ?? [];
	const displayStates = useAgentAttention((state) => state.displayStates);
	const recovery = useMemo(() => recoveryProviders(), []);
	const provider = initial?.provider ?? "codex";

	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const [backendId, setBackendId] = useState<string | undefined>(initial?.backendId);
	const list = backendId ? initial?.providers ?? [provider] : [];
	const {
		registries,
		failed,
		loading: pending,
	} = useBackendLoginRegistries(backendId ?? "local", list, { open: true, observe: true });
	// A server may have Antigravity logins even though it cannot move
	// agents between them for recovery.
	const supportedProviders = backendId !== "local" && initial?.providers
		? initial.providers.filter((id) => recovery.includes(id) || registries.get(id)?.profiles.length)
		: recovery;
	const entry = registries.get(provider);
	const loading = pending.has(provider);
	const key = JSON.stringify([backendId, provider]);
	const [errors, setErrors] = useState<Record<string, string | undefined>>({});
	const setError = (message?: string) => setErrors((current) => ({ ...current, [key]: message }));
	const [observed, setSnapshot] = useState<RecoverySettingsSnapshot>();
	const [enabled, setEnabled] = useState(false);
	const [continueAfterReset, setContinueAfterReset] = useState(false);
	const [goesOn, setGoesOn] = useState(false);
	const [selected, setSelected] = useState<string[]>([]);
	const [savingFor, setSaving] = useState<Record<string, boolean>>({});
	const [profileError, setProfileError] = useState<string>();

	useEffect(() => {
		if (initial?.backendId) setBackendId(initial.backendId);
	}, [initial?.backendId]);

	const snapshot = observed?.providerId === provider && observed.routeAuthority?.profileId === backendId ? observed : undefined;
	const client = useMemo(() => (backendId ? createAccountRecoveryClient(backendId) : undefined), [backendId]);
	const reloading = useRef<string | undefined>(undefined);
	useEffect(() => {
		let current = true;
		void listDureBackendProfiles()
			.then((next) => {
				if (!current) return;
				setProfiles(next);
				setBackendId((id) => {
					if (id) return id;
					return next.find((profile) => profile.default)?.id ?? next[0]?.id;
				});
			})
			.catch((reason: unknown) => {
				if (current) setProfileError(String(reason));
			});
		return () => {
			current = false;
		};
	}, []);
	const local = backendId === "local" || profiles.some((profile) => profile.id === backendId && profile.kind === "local");
	// App accounts are offered only on this computer's backend, where the app
	// registers them.
	const choicesOf = (next: RecoverySettingsSnapshot | undefined) =>
		accountChoices({
			provider,
			profiles: next?.profiles ?? [],
			policy: next?.policy ?? null,
			accounts: local ? accounts : [],
			readings: next?.logins,
			names: next?.names,
		});
	useEffect(() => {
		// A sign-in updates the shared login list but must leave the draft
		// and its original policy revision in place for conflict detection.
		if (reloading.current === key) {
			if (loading) return;
			reloading.current = undefined;
			if (entry) setSnapshot((held) => held && { ...entry, policy: held.policy });
			return;
		}
		reloading.current = undefined;
		const next = loading || failed.has(provider) ? undefined : entry;
		setSnapshot(next);
		setEnabled(next?.policy?.enabled ?? false);
		setContinueAfterReset(next?.policy?.continueAfterReset ?? false);
		setGoesOn(!!(next?.goOnWith?.length || next?.terminalsGoOnWith?.length));
		const { choiceOf } = choicesOf(next);
		setSelected([...new Set(next?.policy?.accounts.map((a) => choiceOf(a.profile.referenceId)) ?? [])]);
	}, [entry, provider, backendId, loading, failed.has(provider)]);
	const { choices: all, choiceOf } = choicesOf(snapshot);
	const hidden = local && queued?.length ? pendingLoginIds(queued, provider, snapshot?.profiles ?? []) : undefined;
	if (hidden) for (const a of accounts) if (a.provider === provider) hidden.delete(choiceOf(a.id));
	const choices = hidden ? all.filter((choice) => !hidden.has(choice.id)) : all;
	const options = new Map(choices.map(({ id, name }) => [id, name]));
	const nowSec = Date.now() / 1000;
	const running = backendId
		? liveAgentsByLogin({ agents, displayStates, agentActivity, backendProfileId: backendId, provider, choiceOf })
		: { byLogin: new Map(), defaultLoginAgents: [] };
	const observations = observeRecoveryChoices({ choices, runningByLogin: running.byLogin, nowSec });

	function profileLabel(profile: DureBackendProfileChoice): string {
		const full = profiles.find((candidate) => candidate.id === profile.id) ?? profile;
		return backendProfileDisplayName(full, sshHosts, t("common.backend.thisComputer"));
	}

	function allowAll() {
		setSelected((current) => [...new Set([...current, ...choices.map((choice) => choice.id)])]);
	}

	function reloadAccounts() {
		reloading.current = key;
		if (backendId) return refreshBackendLogins(backendId, provider);
	}

	async function save() {
		if (!client || !snapshot || loading) return;
		setSaving((keys) => ({ ...keys, [key]: true }));
		setError(undefined);
		try {
			const permitted: RecoveryAccount[] = [];
			for (const referenceId of selected) {
				if (hidden?.has(referenceId)) continue;
				let profile =
					snapshot.profiles.find((entry) => entry.referenceId === referenceId) ??
					snapshot.policy?.accounts.find((entry) => entry.profile.referenceId === referenceId)?.profile;
				const account = local ? accounts.find((entry) => entry.provider === provider && entry.id === referenceId) : undefined;
				if (!profile && account) {
					// Registration is an explicit local offer; remote selection never copies credentials.
					const registered = await registerDureProviderCredentialProfile(
						{
							providerId: provider,
							referenceId,
							profileDirectoryName: providerAccountDirectoryName(account),
						},
						{ profileId: backendId, routeAuthority: snapshot.routeAuthority },
					);
					profile = {
						schemaVersion: 1,
						providerId: provider,
						referenceId,
						credentialGeneration: registered.credential_generation!,
					};
				}
				if (!profile) throw new Error("provider_credential_profile_unavailable");
				permitted.push({
					profile,
					name: options.get(referenceId) ?? referenceId,
				});
			}
			// Taken back for Chats and terminals alike.
			const takenBack =
				!goesOn && (snapshot.goOnWith?.length || snapshot.terminalsGoOnWith?.length)
					? changedGoOnLists(snapshot, () => [])
					: {};
			const policy = await client.put(
				{
					providerId: provider,
					expectedRevision: snapshot.policy?.revision ?? 0,
					idempotencyKey: `recovery-${crypto.randomUUID()}`,
					enabled,
					accounts: permitted,
					continueAfterReset,
					groups: snapshot.policy?.groups,
					...takenBack,
				},
				snapshot.routeAuthority,
			);
			const next = {
				...snapshot,
				policy,
				...takenBack,
				profiles: [
					...snapshot.profiles,
					...permitted
						.map((account) => account.profile)
						.filter((profile) => !snapshot.profiles.some((old) => old.referenceId === profile.referenceId)),
				],
			};
			if (entry) publishRecoverySettings(provider, entry, next);
		} catch (reason) {
			setError(String(reason));
		} finally {
			setSaving((keys) => ({ ...keys, [key]: false }));
		}
	}
	const profile = profiles.find((candidate) => candidate.id === backendId);
	const server = profile ? profileLabel(profile) : backendId && backendId !== "local" ? backendId : t("common.backend.thisComputer");
	return {
		server,
		/** The viewed server when it is not this computer: its accounts are
		 * signed in there. */
		remote:
			profile && !local && snapshot
				? {
						profileId: profile.id,
						name: server,
						loginDirectory: (id: string) => loginDirectoryAmong(provider, id, snapshot.profiles),
					}
				: undefined,
		snapshot,
		reloadAccounts,
		profiles,
		profileLabel,
		backendId,
		setBackendId,
		provider,
		registries,
		failed,
		supportedProviders,
		enabled,
		setEnabled,
		continueAfterReset,
		setContinueAfterReset,
		goOnWith: snapshot?.goOnWith ?? [],
		terminalsGoOnWith: snapshot?.terminalsGoOnWith ?? [],
		goesOn,
		setGoesOn,
		selected,
		setSelected,
		allowAll,
		options: choices,
		observations,
		defaultLoginAgents: running.defaultLoginAgents,
		error: errors[key] ?? profileError,
		loading,
		saving: !!savingFor[key],
		ready: snapshot !== undefined,
		save,
		retryFailed: () => {
			if (backendId) for (const id of failed) void refreshBackendLogins(backendId, id);
		},
		refresh: () => {
			setError();
			if (backendId) void refreshBackendLogins(backendId, provider);
		},
	};
}
