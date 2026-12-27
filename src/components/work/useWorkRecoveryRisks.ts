import { useCallback, useEffect, useMemo, useState } from "react";
import { useRecentUsage } from "@/components/usage/useRecentUsage";
import {
	type AccountRecoveryRisk,
	backendProfileDisplayName,
	findAccountRecoveryRisks,
	recoveryProviders,
} from "@/lib/agents/accountRecoveryOverview";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import {
	type DureBackendProfileSummary,
	listDureBackendProfiles,
} from "@/lib/ipc/dureBackendProfiles";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { providerAccountMeter } from "@/lib/usage/accountUsageMeter";
import { useStore } from "@/store";
import type { Provider } from "@/types";

const OBSERVE_POLL_MS = 5 * 60_000;

interface Pair {
	readonly backendProfileId: string;
	readonly provider: Provider;
}

const pairKey = ({ backendProfileId, provider }: Pair) =>
	`${backendProfileId}\0${provider}`;

/** Observes recovery policies and login usage only for `(server, provider)`
 * pairs that currently have live agents, surfacing grouped high-usage risks
 * with a one-click fix when one healthy alternative login is available. */
export function useWorkRecoveryRisks() {
	const agents = useStore((state) => state.agents);
	const accounts = useStore((state) => state.accounts);
	const agentActivity = useStore((state) => state.agentActivity);
	const sshHosts = useStore((state) => state.sshHosts);
	const displayStates = useAgentAttention((state) => state.displayStates);
	const { u5 } = useRecentUsage(accounts);

	const supported = useMemo(() => new Set(recoveryProviders()), []);
	const activePairs = useMemo<Pair[]>(() => {
		const seen = new Map<string, Pair>();
		for (const agent of agents) {
			if (!supported.has(agent.provider)) continue;
			const state = presentedAgentDisplayState(
				displayStates[agent.id],
				agentActivity[agent.id],
			);
			if (state === "exited") continue;
			const pair: Pair = {
				backendProfileId: agentBackendProfileId(agent),
				provider: agent.provider,
			};
			seen.set(pairKey(pair), pair);
		}
		return [...seen.values()];
	}, [agents, agentActivity, displayStates, supported]);
	const pairsSignature = activePairs.map(pairKey).sort().join("\n");

	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const [snapshots, setSnapshots] = useState<
		ReadonlyMap<string, RecoverySettingsSnapshot>
	>(() => new Map());
	const [dismissed, setDismissed] = useState<ReadonlySet<string>>(
		() => new Set(),
	);
	const [busyId, setBusyId] = useState<string | null>(null);
	const [error, setError] = useState<{
		readonly id: string;
		readonly message: string;
	} | null>(null);
	const [tick, setTick] = useState(0);

	useEffect(() => {
		if (activePairs.length === 0) return;
		let current = true;
		void listDureBackendProfiles()
			.then((next) => {
				if (current) setProfiles(next);
			})
			.catch(() => {});
		return () => {
			current = false;
		};
	}, [activePairs.length > 0]);

	useEffect(() => {
		if (activePairs.length === 0) {
			setSnapshots(new Map());
			return;
		}
		let current = true;
		const load = () => {
			for (const pair of activePairs) {
				const key = pairKey(pair);
				void createAccountRecoveryClient(pair.backendProfileId)
					.get(pair.provider, undefined, { observeLogins: true })
					.then(
						(snapshot) => {
							if (!current) return;
							setSnapshots((prev) => {
								const next = new Map(prev);
								next.set(key, snapshot);
								return next;
							});
						},
						() => {
							// Unreachable or legacy servers stay quiet rather than nagging.
						},
					);
			}
		};
		load();
		const timer = window.setInterval(load, OBSERVE_POLL_MS);
		return () => {
			current = false;
			window.clearInterval(timer);
		};
		// `pairsSignature` captures exact membership of `activePairs`.
	}, [pairsSignature, tick]);

	const risks = useMemo<AccountRecoveryRisk[]>(() => {
		if (activePairs.length === 0 || snapshots.size === 0) return [];
		const nowSec = Date.now() / 1000;
		const thisComputer = t("common.backend.thisComputer");
		const defaultLoginLabel = t("common.systemDefault");
		const collected: AccountRecoveryRisk[] = [];
		for (const pair of activePairs) {
			const snapshot = snapshots.get(pairKey(pair));
			if (!snapshot) continue;
			const profile = profiles.find((p) => p.id === pair.backendProfileId) ?? {
				id: pair.backendProfileId,
				kind: pair.backendProfileId === "local" ? ("local" as const) : ("ssh" as const),
				default: pair.backendProfileId === "local",
			};
			const backendName = backendProfileDisplayName(
				profile,
				sshHosts,
				thisComputer,
			);
			const localDefaultMeter =
				pair.backendProfileId === "local" && u5
					? providerAccountMeter(pair.provider, u5, undefined, undefined, nowSec)
					: null;
			collected.push(
				...findAccountRecoveryRisks({
					backendProfileId: pair.backendProfileId,
					backendName,
					provider: pair.provider,
					snapshot,
					agents,
					displayStates,
					agentActivity,
					localAccounts: pair.backendProfileId === "local" ? accounts : [],
					localDefaultMeter,
					defaultLoginLabel,
					nowSec,
				}),
			);
		}
		return collected
			.filter(
				(risk) => !dismissed.has(`${risk.id}\0${risk.resetsAtMs ?? "none"}`),
			)
			.sort(
				(a, b) =>
					b.usedPercent - a.usedPercent || b.agents.length - a.agents.length,
			);
	}, [
		accounts,
		activePairs,
		agentActivity,
		agents,
		dismissed,
		displayStates,
		profiles,
		snapshots,
		sshHosts,
		u5,
	]);

	const quickEnable = useCallback(async (risk: AccountRecoveryRisk) => {
		if (!risk.canQuickEnable) return;
		setBusyId(risk.id);
		setError(null);
		try {
			const client = createAccountRecoveryClient(risk.backendProfileId);
			const policy = await client.put(
				{
					providerId: risk.provider,
					expectedRevision: risk.policyRevision,
					idempotencyKey: `recovery-quick-${crypto.randomUUID()}`,
					enabled: true,
					accounts: [...risk.quickEnableAccounts],
					continueAfterReset: risk.continueAfterReset,
					groups: risk.groups,
				},
				risk.routeAuthority,
			);
			const key = pairKey({
				backendProfileId: risk.backendProfileId,
				provider: risk.provider,
			});
			setSnapshots((prev) => {
				const existing = prev.get(key);
				if (!existing) return prev;
				const next = new Map(prev);
				next.set(key, { ...existing, policy });
				return next;
			});
			setTick((value) => value + 1);
		} catch (reason) {
			setError({ id: risk.id, message: String(reason) });
		} finally {
			setBusyId(null);
		}
	}, []);

	const dismiss = useCallback((risk: AccountRecoveryRisk) => {
		setDismissed((prev) => {
			const next = new Set(prev);
			next.add(`${risk.id}\0${risk.resetsAtMs ?? "none"}`);
			return next;
		});
	}, []);

	const openSettings = useCallback((risk: AccountRecoveryRisk) => {
		openSettingsPage("accounts", {
			server: risk.backendProfileId,
			provider: risk.provider,
		});
	}, []);

	return { risks, busyId, error, quickEnable, dismiss, openSettings };
}
