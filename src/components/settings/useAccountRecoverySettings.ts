import { useEffect, useMemo, useRef, useState } from "react";
import {
	backendProfileDisplayName,
	liveAgentsByLogin,
	observeRecoveryChoices,
	type RecoveryChoiceObservation,
	recoveryProviders,
} from "@/lib/agents/accountRecoveryOverview";
import type { RecoveryAccount } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import {
	accountChoices,
	loginDirectoryAmong,
} from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import {
	type DureBackendProfileChoice,
	type DureBackendProfileSummary,
	listDureBackendProfiles,
} from "@/lib/ipc/dureBackendProfiles";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { useStore } from "@/store";
import type { Provider } from "@/types";

export interface AccountRecoveryInitialTarget {
	readonly backendId?: string;
	readonly provider?: Provider;
	readonly paused?: boolean;
}

export function useAccountRecoverySettings(
	initial?: AccountRecoveryInitialTarget,
) {
	const accounts = useStore((state) => state.accounts);
	const agents = useStore((state) => state.agents) ?? [];
	const agentActivity = useStore((state) => state.agentActivity) ?? {};
	const sshHosts = useStore((state) => state.sshHosts) ?? [];
	const displayStates = useAgentAttention((state) => state.displayStates);
	const supportedProviders = useMemo(() => recoveryProviders(), []);
	const initialProvider =
		initial?.provider && supportedProviders.includes(initial.provider)
			? initial.provider
			: "codex";

	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const [backendId, setBackendId] = useState<string | undefined>(
		initial?.backendId,
	);
	const [provider, setProvider] = useState<Provider>(initialProvider);
	const [observed, setSnapshot] = useState<RecoverySettingsSnapshot>();
	const [enabled, setEnabled] = useState(false);
	const [continueAfterReset, setContinueAfterReset] = useState(false);
	const [selected, setSelected] = useState<string[]>([]);
	const [error, setError] = useState<string>();
	const [loading, setLoading] = useState(false);
	const [saving, setSaving] = useState(false);
	const [revision, setRevision] = useState(0);

	useEffect(() => {
		if (initial?.backendId) setBackendId(initial.backendId);
	}, [initial?.backendId]);

	useEffect(() => {
		if (initial?.provider && supportedProviders.includes(initial.provider)) {
			setProvider(initial.provider);
		}
	}, [initial?.provider, supportedProviders]);

	const snapshot =
		observed?.providerId === provider &&
		observed.routeAuthority.profileId === backendId
			? observed
			: undefined;
	const client = useMemo(
		() => (backendId ? createAccountRecoveryClient(backendId) : undefined),
		[backendId],
	);
	const viewed = useRef({ client, provider });
	viewed.current = { client, provider };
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
				if (current) setError(String(reason));
			});
		return () => {
			current = false;
		};
	}, []);
	const local =
		profiles.find((profile) => profile.id === backendId)?.kind === "local";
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
		setSnapshot(undefined);
		if (!client || initial?.paused || (initial?.provider && initialProvider !== provider)) return;
		let current = true;
		setLoading(true);
		setError(undefined);
		void client
			.get(provider, undefined, { observeLogins: true })
			.then((next) => {
				if (!current) return;
				setSnapshot(next);
				setEnabled(next.policy?.enabled ?? false);
				setContinueAfterReset(next.policy?.continueAfterReset ?? false);
				// One login stays one choice whichever of its IDs the policy names.
				const { choiceOf } = choicesOf(next);
				setSelected([
					...new Set(
						next.policy?.accounts.map((account) =>
							choiceOf(account.profile.referenceId),
						) ?? [],
					),
				]);
			})
			.catch((reason: unknown) => {
				if (current) setError(String(reason));
			})
			.finally(() => {
				if (current) setLoading(false);
			});
		return () => {
			current = false;
		};
	}, [client, provider, revision, initial?.paused, initial?.provider, initialProvider]);
	const { choices, choiceOf } = choicesOf(snapshot);
	const options = new Map(choices.map(({ id, name }) => [id, name]));
	const nowSec = Date.now() / 1000;
	const running = useMemo(
		() =>
			backendId
				? liveAgentsByLogin({
						agents,
						displayStates,
						agentActivity,
						backendProfileId: backendId,
						provider,
						choiceOf,
					})
				: {
						byLogin: new Map(),
						defaultLoginAgents: [],
						totalLive: 0,
					},
		[agents, displayStates, agentActivity, backendId, provider, choiceOf],
	);
	const observations: readonly RecoveryChoiceObservation[] = useMemo(
		() =>
			observeRecoveryChoices({
				choices,
				runningByLogin: running.byLogin,
				nowSec,
			}),
		[choices, running.byLogin, nowSec],
	);

	function profileLabel(profile: DureBackendProfileChoice): string {
		const full =
			profiles.find((candidate) => candidate.id === profile.id) ?? profile;
		return backendProfileDisplayName(
			full,
			sshHosts,
			t("common.backend.thisComputer"),
		);
	}

	function allowAll() {
		setSelected((current) => {
			const next = [...current];
			for (const choice of choices) {
				if (!next.includes(choice.id)) next.push(choice.id);
			}
			return next;
		});
	}

	/** Reads the accounts again and keeps what was changed but not saved, with
	 * the policy it was changed from: a save still conflicts with a newer one. */
	async function reloadAccounts() {
		const view = client;
		if (!view) return;
		const shown = () =>
			viewed.current.client === view && viewed.current.provider === provider;
		try {
			const next = await view.get(provider, undefined, { observeLogins: true });
			if (shown())
				setSnapshot((held) => (held ? { ...next, policy: held.policy } : held));
		} catch (reason) {
			if (shown()) setError(String(reason));
		}
	}

	async function save() {
		if (!client || !snapshot) return;
		setSaving(true);
		setError(undefined);
		try {
			const permitted: RecoveryAccount[] = [];
			for (const referenceId of selected) {
				let profile =
					snapshot.profiles.find(
						(entry) => entry.referenceId === referenceId,
					) ??
					snapshot.policy?.accounts.find(
						(entry) => entry.profile.referenceId === referenceId,
					)?.profile;
				const account = local
					? accounts.find(
							(entry) =>
								entry.provider === provider && entry.id === referenceId,
						)
					: undefined;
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
				if (!profile)
					throw new Error("provider_credential_profile_unavailable");
				permitted.push({
					profile,
					name: options.get(referenceId) ?? referenceId,
				});
			}
			const policy = await client.put(
				{
					providerId: provider,
					expectedRevision: snapshot.policy?.revision ?? 0,
					idempotencyKey: `recovery-${crypto.randomUUID()}`,
					enabled,
					accounts: permitted,
					continueAfterReset,
					groups: snapshot.policy?.groups,
				},
				snapshot.routeAuthority,
			);
			setSnapshot({
				...snapshot,
				policy,
				profiles: [
					...snapshot.profiles,
					...permitted
						.map((account) => account.profile)
						.filter(
							(profile) =>
								!snapshot.profiles.some(
									(old) => old.referenceId === profile.referenceId,
								),
						),
				],
			});
		} catch (reason) {
			setError(String(reason));
		} finally {
			setSaving(false);
		}
	}
	const profile = profiles.find((candidate) => candidate.id === backendId);
	return {
		/** The viewed server when it is not this computer: its accounts are
		 * signed in there. */
		remote:
			profile && !local && snapshot
				? {
						profileId: profile.id,
						name: profileLabel(profile),
						loginDirectory: (id: string) =>
							loginDirectoryAmong(provider, id, snapshot.profiles),
					}
				: undefined,
		snapshot,
		reloadAccounts,
		profiles,
		profileLabel,
		backendId,
		setBackendId,
		provider,
		setProvider,
		supportedProviders,
		enabled,
		setEnabled,
		continueAfterReset,
		setContinueAfterReset,
		selected,
		setSelected,
		allowAll,
		options: choices,
		observations,
		defaultLoginAgents: running.defaultLoginAgents,
		error,
		loading,
		saving,
		ready: snapshot !== undefined,
		save,
		refresh: () => setRevision((value) => value + 1),
	};
}
