// Loads per-project allowed account sets, outside agents, and selectable
// accounts for this computer and each configured server (#4643, #3734).
import { useCallback, useEffect, useMemo, useState } from "react";
import { accountProviders } from "@/lib/agents/providers";
import { currentLang, t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import {
	clearProjectAccounts,
	listProjectAccounts,
	PROJECT_ACCOUNTS_UNREADABLE_CODE,
	type ProjectAccountsOutsideAgentV1,
	type ProjectAllowedAccountV1,
	readProjectAccounts,
	saveProjectAccounts,
} from "@/lib/ipc/dureProjectAccounts";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { backendsByAttention } from "@/lib/platform/backendStatus";
import {
	DEFAULT_ACCOUNT_ID,
	type SelectableProjectAccount,
} from "@/lib/settings/projectAccountsModel";
import { type PhoneServer, phoneServers } from "@/lib/settings/serverPhones";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { useStore } from "@/store";
import type { AccountProfile } from "@/types";

export interface ProjectAccountsRowState {
	readonly projectId: string;
	readonly projectName: string;
	readonly restricted: boolean;
	readonly accounts: readonly ProjectAllowedAccountV1[];
	readonly outsideAgents: readonly ProjectAccountsOutsideAgentV1[];
	readonly unreadable?: boolean;
}

export interface ProjectAccountsPlaceState {
	readonly profileId: string;
	/** Undefined for this computer ("local"). */
	readonly server?: PhoneServer;
	readonly projects: readonly ProjectAccountsRowState[];
	readonly availableAccounts: readonly SelectableProjectAccount[];
	readonly loading: boolean;
}

function isUnreadableError(error: unknown): boolean {
	if (error instanceof DureBackendRequestError) {
		return error.code === PROJECT_ACCOUNTS_UNREADABLE_CODE;
	}
	if (error && typeof error === "object" && "code" in error) {
		return (error as { code?: unknown }).code === PROJECT_ACCOUNTS_UNREADABLE_CODE;
	}
	return false;
}

function fullStatus(
	usage: {
		fiveHour?: { usedPercent: number; resetsAtMs?: number | null } | null;
		weekly?: { usedPercent: number; resetsAtMs?: number | null } | null;
	} | null,
	nowMs: number,
): SelectableProjectAccount["status"] | undefined {
	if (!usage) return undefined;
	const full = [usage.fiveHour, usage.weekly].find(
		(w) =>
			w &&
			w.usedPercent >= 100 &&
			(w.resetsAtMs == null || w.resetsAtMs > nowMs),
	);
	if (!full?.resetsAtMs) return undefined;
	return {
		kind: "full",
		text: t("settings.projectAccounts.fullUntil", {
			time: clockTimeLabel(full.resetsAtMs, currentLang(), nowMs),
		}),
	};
}

async function loadSelectableAccounts(
	profileId: string,
	localAccounts: readonly AccountProfile[],
): Promise<SelectableProjectAccount[]> {
	const client = createAccountRecoveryClient(profileId);
	const providers = accountProviders();
	const nowMs = Date.now();
	const results = await Promise.all(
		providers.map(async (provider): Promise<SelectableProjectAccount[]> => {
			try {
				const snapshot = await client.get(provider, undefined, {
					observeLogins: true,
				});
				const items: SelectableProjectAccount[] = [];
				items.push({
					providerId: provider,
					accountId: DEFAULT_ACCOUNT_ID,
					label: t("common.systemDefault"),
					...(snapshot.defaultProviderIdentity
						? { providerIdentity: snapshot.defaultProviderIdentity }
						: {}),
				});
				const seen = new Set<string>();
				for (const profile of snapshot.profiles) {
					if (seen.has(profile.credentialGeneration)) continue;
					seen.add(profile.credentialGeneration);
					const localMatch =
						profileId === "local"
							? localAccounts.find(
									(a) =>
										a.provider === provider && a.id === profile.referenceId,
								)
							: undefined;
					const label =
						snapshot.names?.get(profile.credentialGeneration) ??
						localMatch?.name ??
						profile.referenceId;
					const reading = snapshot.logins?.get(profile.credentialGeneration);
					const status: SelectableProjectAccount["status"] | undefined =
						reading?.signedIn === false
							? {
									kind: "signed_out",
									text: t("settings.projectAccounts.signedOut"),
								}
							: fullStatus(reading?.usage ?? null, nowMs);
					items.push({
						providerId: provider,
						accountId: profile.referenceId,
						label,
						...(reading?.providerIdentity
							? { providerIdentity: reading.providerIdentity }
							: {}),
						...(status ? { status } : {}),
					});
				}
				return items;
			} catch {
				if (profileId !== "local") return [];
				const fallback: SelectableProjectAccount[] = [
					{
						providerId: provider,
						accountId: DEFAULT_ACCOUNT_ID,
						label: t("common.systemDefault"),
					},
				];
				for (const account of localAccounts) {
					if (account.provider !== provider) continue;
					fallback.push({
						providerId: provider,
						accountId: account.id,
						label: account.name,
					});
				}
				return fallback;
			}
		}),
	);
	return results.flat();
}

async function loadPlace(
	profileId: string,
	server: PhoneServer | undefined,
	localAccounts: readonly AccountProfile[],
): Promise<ProjectAccountsPlaceState | null> {
	const listed = await listProjectAccounts(profileId).catch(() => null);
	if (!listed) return null;

	const request = createDureBackendRequester({
		profileId,
		invalidResponseCode: "client_project_accounts_response_invalid",
		invalidResponseMessage: "settings.projectAccounts.loadFailed",
		backendChangedCode: "client_project_accounts_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "client_project_accounts_failed",
		requestFailedMessage: "settings.projectAccounts.loadFailed",
	});
	const backendProjects = await request(
		"projects.list",
		{ schemaVersion: 1, maxItems: 128 },
		{ kind: "complete_selected_snapshot" },
	)
		.then(({ result }) => {
			if (!Array.isArray(result.projects)) return [];
			const parsed: { id: string; name: string }[] = [];
			for (const value of result.projects) {
				const rec = asRecord(value);
				if (
					rec &&
					typeof rec.id === "string" &&
					rec.id &&
					typeof rec.displayName === "string"
				) {
					parsed.push({ id: rec.id, name: rec.displayName });
				}
			}
			return parsed;
		})
		.catch(() => []);

	const byId = new Map<string, string>();
	for (const p of backendProjects) byId.set(p.id, p.name);
	for (const entry of listed.projects) {
		if (!byId.has(entry.projectId)) byId.set(entry.projectId, entry.projectId);
	}
	const listedMap = new Map(
		listed.projects.map((entry) => [entry.projectId, entry]),
	);

	const [rows, availableAccounts] = await Promise.all([
		Promise.all(
			[...byId.entries()].map(
				async ([projectId, projectName]): Promise<ProjectAccountsRowState> => {
					const summary = listedMap.get(projectId);
					if (summary || listed.unreadable.length > 0) {
						try {
							const detail = await readProjectAccounts(profileId, projectId);
							if (detail) {
								return {
									projectId,
									projectName,
									restricted: detail.restricted,
									accounts: detail.accounts,
									outsideAgents: detail.outsideAgents,
								};
							}
						} catch (error) {
							if (isUnreadableError(error)) {
								return {
									projectId,
									projectName,
									restricted: true,
									accounts: [],
									outsideAgents: [],
									unreadable: true,
								};
							}
						}
					}
					return {
						projectId,
						projectName,
						restricted: summary?.restricted ?? false,
						accounts: summary?.accounts ?? [],
						outsideAgents: [],
					};
				},
			),
		),
		loadSelectableAccounts(profileId, localAccounts),
	]);

	rows.sort((a, b) => a.projectName.localeCompare(b.projectName));
	return {
		profileId,
		server,
		projects: rows,
		availableAccounts,
		loading: false,
	};
}

export function useProjectAccountsSettings(enabled = true) {
	const hosts = useStore((state) => state.sshHosts);
	const localAccounts = useStore((state) => state.accounts);
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const [here, setHere] = useState<ProjectAccountsPlaceState | null>(null);
	const [servers, setServers] = useState<readonly PhoneServer[]>([]);
	const [there, setThere] = useState<
		ReadonlyMap<string, ProjectAccountsPlaceState>
	>(new Map());
	const [reads, setReads] = useState(0);

	useEffect(() => {
		if (!enabled) return;
		let current = true;
		const run = async () => {
			const [localPlace, profiles] = await Promise.all([
				loadPlace("local", undefined, localAccounts),
				listDureBackendProfilesIfAny().catch(() => []),
			]);
			if (!current) return;
			setHere(localPlace);
			const remoteServers = phoneServers(profiles, hosts);
			setServers(remoteServers);
			await Promise.all(
				remoteServers.map(async (server) => {
					const place = await loadPlace(
						server.profileId,
						server,
						localAccounts,
					);
					if (current && place) {
						setThere((prev) => new Map(prev).set(server.profileId, place));
					}
				}),
			);
		};
		void run();
		return () => {
			current = false;
		};
	}, [enabled, reads, hosts, localAccounts]);

	const reload = useCallback(() => setReads((n) => n + 1), []);

	const save = useCallback(
		async (
			profileId: string,
			projectId: string,
			accounts: readonly ProjectAllowedAccountV1[],
			replace = false,
		) => {
			await saveProjectAccounts(profileId, projectId, accounts, replace);
			reload();
		},
		[reload],
	);

	const clear = useCallback(
		async (profileId: string, projectId: string, replace = false) => {
			await clearProjectAccounts(profileId, projectId, replace);
			reload();
		},
		[reload],
	);

	const places = useMemo(() => {
		const order = backendsByAttention(backends).map(
			({ profileId }) => profileId,
		);
		const rank = ({ profileId }: PhoneServer) => {
			const at = order.indexOf(profileId);
			return at < 0 ? order.length : at;
		};
		const orderedServers = [...servers]
			.sort((a, b) => rank(a) - rank(b))
			.map((server) => there.get(server.profileId))
			.filter((place): place is ProjectAccountsPlaceState => Boolean(place));
		return [...(here ? [here] : []), ...orderedServers];
	}, [here, servers, there, backends]);

	return { places, save, clear, reload };
}
