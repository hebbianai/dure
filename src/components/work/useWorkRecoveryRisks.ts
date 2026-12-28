import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { useRecentUsage } from "@/components/usage/useRecentUsage";
import {
	type AccountRecoveryRisk,
	backendProfileDisplayName,
	findAccountRecoveryRisks,
	recoveryProviders,
} from "@/lib/agents/accountRecoveryOverview";
import type { RecoveryPolicy } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { useBackendLoginSnapshotsForProviders } from "@/lib/agents/backendLoginRegistry";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient, type RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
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

function recoveryKey(risk: AccountRecoveryRisk): string {
	return JSON.stringify([risk.agents.map((agent) => agent.id).sort(), risk.planned]);
}

/** Work observes usage independently. Registry reads can omit usage, and
 * writing Work's polling state there would reset an open Settings draft. */
function useWorkLoginUsage(pairs: readonly Pair[]) {
	const registry = useBackendLoginSnapshotsForProviders(PROVIDERS);
	const [snapshots, setSnapshots] = useState<ReadonlyMap<string, RecoverySettingsSnapshot>>(() => new Map());
	const latest = useRef(new Map<string, symbol>());
	const signature = pairs.map(pairKey).sort().join("\n");

	const observe = useCallback((pair: Pair, saved?: RecoveryPolicy) => {
		const key = pairKey(pair);
		const request = Symbol();
		latest.current.set(key, request);
		if (saved) {
			setSnapshots((previous) => {
				const entry = previous.get(key);
				if (!entry || (entry.policy?.revision ?? 0) >= saved.revision) return previous;
				return new Map(previous).set(key, { ...entry, policy: saved });
			});
		}
		void createAccountRecoveryClient(pair.backendProfileId)
			.get(pair.provider, undefined, { observeLogins: true })
			.then(
				(snapshot) => {
					if (latest.current.get(key) !== request) return;
					setSnapshots((previous) => {
						// An observation can still carry the policy from before a save.
						const policy = previous.get(key)?.policy;
						const next = policy && policy.revision > (snapshot.policy?.revision ?? 0)
							? { ...snapshot, policy } : snapshot;
						return new Map(previous).set(key, next);
					});
				},
				() => {
					if (latest.current.get(key) !== request) return;
					setSnapshots((previous) => {
						const next = new Map(previous);
						next.delete(key);
						return next;
					});
				},
			);
	}, []);

	useEffect(() => {
		const requests = latest.current;
		const active = new Set(pairs.map(pairKey));
		setSnapshots((previous) => new Map([...previous].filter(([key]) => active.has(key))));
		if (!pairs.length) return;
		const poll = () => {
			for (const pair of pairs) observe(pair);
		};
		poll();
		const timer = window.setInterval(poll, OBSERVE_POLL_MS);
		return () => {
			window.clearInterval(timer);
			requests.clear();
		};
		// Only a change to the server/provider membership restarts observation.
	}, [signature, observe]);

	useEffect(() => {
		for (const { profileId, provider, snapshot: { policy } } of registry) {
			const pair = { backendProfileId: profileId, provider };
			const current = snapshots.get(pairKey(pair));
			if (current && policy && latest.current.has(pairKey(pair)) && policy.revision > (current.policy?.revision ?? 0))
				observe(pair, policy);
		}
	}, [registry, snapshots, observe]);

	return { snapshots, observe };
}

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
	const { snapshots, observe } = useWorkLoginUsage(activePairs);

	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const nowMs = useNowTick(activePairs.length > 0);
	const [dismissed, setDismissed] = useState<ReadonlySet<string>>(
		() => new Set(),
	);
	const [closed, setClosed] = useState<ReadonlyMap<string, Pair & { key: string }>>(() => new Map());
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

	const risks = useMemo<AccountRecoveryRisk[]>(() => {
		if (activePairs.length === 0 || snapshots.size === 0) return [];
		const nowSec = nowMs / 1000;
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

	// An unavailable server says nothing about a dismissed notice. Only
	// forget it when the login changes or a successful read clears it.
	useEffect(() => {
		if (!closed.size) return;
		const next = new Map(closed);
		for (const [id, previous] of closed) {
			const current = risks.find((risk) => risk.id === id);
			if (current) {
				if (current.reason === "no_healthy_target" && recoveryKey(current) === previous.key) continue;
			} else if (activePairs.some((pair) => pairKey(pair) === pairKey(previous))) {
				if (!snapshots.has(pairKey(previous)) ||
					!Object.values(limitRecovery).some((facts) => facts[previous.backendProfileId] !== undefined)) continue;
			}
			next.delete(id);
		}
		if (next.size !== closed.size) setClosed(next);
	}, [activePairs, closed, limitRecovery, risks, snapshots]);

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
			observe(risk, policy);
		} catch (reason) {
			setError({ id: risk.id, message: String(reason) });
		} finally {
			setBusyId(null);
		}
	}, [observe]);

	const dismiss = useCallback((risk: AccountRecoveryRisk) => {
		if (risk.reason === "no_healthy_target") {
			setClosed((previous) => new Map(previous).set(risk.id, {
				backendProfileId: risk.backendProfileId,
				provider: risk.provider,
				key: recoveryKey(risk),
			}));
			return;
		}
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

	const visible = risks.filter((risk) =>
		risk.reason !== "no_healthy_target" || closed.get(risk.id)?.key !== recoveryKey(risk),
	);
	return { risks: visible, busyId, error, quickEnable, dismiss, openSettings };
}
