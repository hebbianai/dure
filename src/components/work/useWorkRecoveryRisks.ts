import { useCallback, useEffect, useMemo, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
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
import {
	publishRecoverySettings,
	refreshBackendLogins,
	useBackendLoginSnapshotsForProviders,
} from "@/lib/agents/backendLoginRegistry";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import {
	type DureBackendProfileSummary,
	listDureBackendProfiles,
} from "@/lib/ipc/dureBackendProfiles";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { providerAccountMeter } from "@/lib/usage/accountUsageMeter";
import { useStore } from "@/store";
import type { Provider } from "@/types";

const PROVIDERS = recoveryProviders();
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
	const limitRecovery = useAgentAttention((state) => state.limitRecovery);
	const { u5 } = useRecentUsage(accounts);

	const snapshots = useBackendLoginSnapshotsForProviders(PROVIDERS);
	const activePairs = useMemo<Pair[]>(() => {
		const seen = new Map<string, Pair>();
		for (const agent of agents) {
			if (!PROVIDERS.includes(agent.provider)) continue;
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
	}, [agents, agentActivity, displayStates]);
	const pairsSignature = activePairs.map(pairKey).sort().join("\n");

	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const nowMs = useNowTick(activePairs.length > 0);
	const [dismissed, setDismissed] = useState<ReadonlySet<string>>(
		() => new Set(),
	);
	const [busyId, setBusyId] = useState<string | null>(null);
	const [error, setError] = useState<{
		readonly id: string;
		readonly message: string;
	} | null>(null);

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
		if (activePairs.length === 0) return;
		// Settings publishes edits to the same registry. Poll only as a
		// backstop for provider usage and changes made outside this window.
		const load = () => {
			for (const pair of activePairs)
				void refreshBackendLogins(pair.backendProfileId, pair.provider);
		};
		load();
		const timer = window.setInterval(load, OBSERVE_POLL_MS);
		return () => window.clearInterval(timer);
		// `pairsSignature` captures exact membership of `activePairs`.
	}, [pairsSignature]);

	const risks = useMemo<AccountRecoveryRisk[]>(() => {
		if (activePairs.length === 0 || snapshots.length === 0) return [];
		const nowSec = nowMs / 1000;
		const thisComputer = t("common.backend.thisComputer");
		const defaultLoginLabel = t("common.systemDefault");
		const collected: AccountRecoveryRisk[] = [];
		for (const pair of activePairs) {
			const snapshot = snapshots.find(({ profileId, provider, failed }) =>
				!failed && profileId === pair.backendProfileId && provider === pair.provider,
			)?.snapshot;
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
					limitRecovery,
					localAccounts: pair.backendProfileId === "local" ? accounts : [],
					localDefaultMeter,
					defaultLoginLabel,
					nowSec,
				}),
			);
		}
		return collected
			.filter(
				(risk) => risk.reason === "no_healthy_target" || !dismissed.has(`${risk.id}\0${risk.resetsAtMs ?? "none"}`),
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
		limitRecovery,
		nowMs,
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
			const entry = snapshots.find(({ profileId, provider }) =>
				profileId === risk.backendProfileId && provider === risk.provider,
			);
			if (entry) publishRecoverySettings(risk.provider, entry.snapshot, { ...entry.snapshot, policy });
		} catch (reason) {
			setError({ id: risk.id, message: String(reason) });
		} finally {
			setBusyId(null);
		}
	}, [snapshots]);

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
