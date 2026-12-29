import { isActiveProvider } from "@/lib/agents/providerCatalog";
import { useEffect } from "react";
import { useCloudChoice, withCloudChoice } from "./useCloudChoice";
import { useCloudEnvironments } from "./useCloudEnvironments";
import { resolveQuickDispatchProject } from "@/lib/agents/quickDispatch/quickDispatchDefaults";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { supportsAccounts } from "@/lib/agents/providers";
import {
	providerAccountMeter,
	providerAccountWeeklyUse,
} from "@/lib/usage/accountUsageMeter";
import { useClockValue } from "@/components/spaces/useNowTick";
import { useProjectRepository } from "@/components/agents/useProjectRepository";
import { useStore } from "@/store";
import {
	useAvailableProviders,
	useVisibleProviders,
} from "@/lib/agents/agentInstalls";
import { firstLocalChatDownloadNoticeKey } from "@/lib/agents/agentSpawnRuntime";
import { resolveDefaultProvider } from "@/lib/agents/defaultProvider";
import { cannotRunHere } from "@/lib/agents/windowsLimits";
import { initialAgentLaunchAccountId } from "@/lib/agents/agentLaunchCredential";
import { useHostBackend } from "@/components/agents/addAgent/useHostBackend";
import { hostsCanHaveBackends } from "@/lib/platform/backendHostRows";
import { supportsDureProviderCredentialSpawn } from "@/lib/ipc/dureProviderCredentialProfile";
import { startsInTerminal, workNewBackendSetup } from "@/lib/work/workNewBackendSetup";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { useBackendLaunchPermission } from "@/lib/settings/backendLaunchFeatures";
import {
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { providerCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import {
	catalogModelMenu,
	catalogEffortOptions,
} from "@/lib/agents/providerModels";
import { useWorkNewStore, type NewAgentChoices } from "@/lib/work/workNewStore";
import { useWorkConversations } from "./useWorkConversations";
import { chosenCheckout, newAgentFolder } from "@/lib/work/newAgentCheckout";
import { accountAtLimit, onlyCurrentLead } from "@/lib/work/newAgentDraft";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import type { QuickDispatchPrefill } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import type { Provider } from "@/types";

export function useWorkNew(observe = true) {
	const focusCtx = useStore((state) => state.focusCtx);
	const agents = useStore((state) => state.agents);
	const activeSpaceId = useStore((state) => state.activeSpaceId);
	const projects = useStore((state) => state.projects);
	const accounts = useStore((state) => state.accounts);
	const hosts = useStore((state) => state.sshHosts);
	const inspectChosenFolder = useStore((state) => state.inspectChosenFolder);
	const uiPrefs = useStore((state) => state.uiPrefs);
	const preferred = uiPrefs.defaultProvider && isActiveProvider(uiPrefs.defaultProvider) ? uiPrefs.defaultProvider : undefined;
	const activeAccounts = useStore((state) => state.activeAccounts);
	const installed = useStore((state) => state.installedAgents);
	const installedDetected = useStore((state) => state.installedAgentsDetected);
	const available = useAvailableProviders();
	const providers = useVisibleProviders();
	const conversations = useWorkConversations();
	const provider = resolveDefaultProvider(
		preferred && cannotRunHere(preferred, { hostId: null }) ? undefined : preferred,
		available,
		installed.filter((id) => !cannotRunHere(id, { hostId: null })),
	);
	const initialProject =
		projects.find(
			(project) => project.id === conversations.selected?.agent?.app.projectId,
		) ??
		resolveQuickDispatchProject({
			focusCtx,
			agents,
			projects,
			allowFallback: false,
		});
	/** The app's own selection. It knows only this computer's accounts. */
	const selectedAccount = (provider: Provider, hostId: string | null) =>
		hostId ? null : initialAgentLaunchAccountId(provider, accounts, activeAccounts[provider]);
	const initial: NewAgentChoices = {
		projectId: initialProject?.id ?? null,
		hostId: initialProject?.sshHostId ?? null,
		provider,
		accountChoice: "app_selected",
		accountId: selectedAccount(provider, initialProject?.sshHostId ?? null),
		model: null,
		effort: null,
		permission: "inherit",
		name: null,
		reportsTo: null,
	};
	const state = useWorkNewStore();
	const picked = state.choices ?? initial;
	const cloudChoice = useCloudChoice(
		observe && state.open,
		picked,
		picked.folderPath ?? projects.find((project) => project.id === picked.projectId)?.path,
	);
	const choices = withCloudChoice(picked, cloudChoice.choice);
	// If local provider detection resolves after Work + New already opened on
	// an Auto default, switch to the resolved installed provider unless the
	// person explicitly chose one, picked a server/cloud, or started sending.
	useEffect(() => {
		if (
			!state.open ||
			!state.choices ||
			state.attempt ||
			state.providerChosen ||
			preferred !== undefined ||
			state.choices.hostId !== null ||
			state.choices.cloud ||
			state.choices.cloudIfPossible ||
			!installedDetected ||
			installed.length === 0 ||
			state.choices.provider === provider
		) {
			return;
		}
		state.applyAutoProvider(
			provider,
			selectedAccount(provider, state.choices.hostId),
		);
	}, [
		state.open,
		state.choices,
		state.attempt,
		state.providerChosen,
		state.applyAutoProvider,
		preferred,
		installedDetected,
		installed,
		provider,
		accounts,
		activeAccounts,
	]);
	const project = projects.find((project) => project.id === choices.projectId);
	const folder = newAgentFolder(choices, projects);
	const repository = useProjectRepository(
		folder ?? null,
		state.open && observe,
	);
	const isRepo =
		repository.state?.status === "repository" ||
		(folder?.isRepo === true && repository.state?.status !== "not_repository");
	const backend = useHostBackend(observe ? choices.hostId : null);
	const done = backend.run?.phase === "done" ? backend.run : undefined;
	useEffect(() => {
		if (done) backend.retry();
	}, [done, backend.retry]);
	// A fresh route can answer before the watch replaces its old "gone" row.
	const setupFinished = backend.profileId && done;
	const backendSetup = setupFinished ? undefined : workNewBackendSetup(
		choices, backend.row, backend.run, hostsCanHaveBackends(),
	);
	const profile = choices.hostId ? (backendSetup ? undefined : backend.profileId) : "local";
	const remoteProfile =
		observe &&
		state.open &&
		choices.hostId &&
		!choices.cloud &&
		profile &&
		profile !== "local"
			? profile
			: undefined;
	const backendPermission = useBackendLaunchPermission(
		remoteProfile,
		choices.provider,
	);
	const logins = useBackendLogins(profile, choices.provider, {
		open: state.open,
		observe: true,
	});
	const environments = useCloudEnvironments(
		observe && state.open && !state.attempt,
		choices,
		logins,
		choices.folderPath ?? project?.path,
	);
	// A server without a backend lists no logins. An agent started in its
	// terminal takes this computer's accounts, as one started from a Space does.
	const inTerminal = startsInTerminal(backendSetup);
	const accountChoices =
		choices.hostId && !inTerminal
			? logins.registry
				? registryLoginChoices(choices.provider, logins.registry).choices
				: []
			: inTerminal && !supportsDureProviderCredentialSpawn(choices.provider)
				? []
				: appAccountChoices(choices.provider, accounts, logins.registry).choices;
	const account = accounts.find((account) => account.id === choices.accountId);
	const catalog = useProviderCatalog(
		!profile
			? undefined
			: choices.accountId && (choices.hostId || !account)
				? {
						key: JSON.stringify([profile, choices.provider, choices.accountId]),
						load: async () => {
							throw new Error("provider_catalog_scope_unavailable");
						},
					}
				: providerCatalogSource(choices.provider, profile, account),
	);
	useEffect(() => {
		if (setupFinished) void catalog.refresh();
	}, [setupFinished]);
	const models = catalogModelMenu(
		choices.provider,
		catalog.catalog?.models ?? [],
	);
	const efforts = catalogEffortOptions(
		choices.provider,
		catalog.catalog?.models ?? [],
		choices.model,
	);
	const lead = onlyCurrentLead(
		choices.projectId,
		conversations.rows.map((row) => ({
			row,
			projectId: row.agent?.app.projectId,
			lead: row.agent?.leads === true,
			current: row.agent?.session === "live",
		})),
	)?.row;
	const usage = accountChoices.find(
		(account) => account.id === choices.accountId,
	)?.reading?.usage;
	const usageReport = useAccountUsageReport(
		choices.provider,
		// Only for a login another account could be chosen over.
		supportsAccounts(choices.provider) &&
			state.open &&
			observe &&
			!choices.hostId,
	);
	const weeklyPercent = useClockValue((now) => {
		if (
			usage?.weekly &&
			(usage.weekly.resetsAtMs === null || usage.weekly.resetsAtMs > now)
		)
			return usage.weekly.usedPercent;
		return usageReport
			? (providerAccountWeeklyUse(
					choices.provider,
					usageReport,
					choices.accountId ?? undefined,
					now / 1000,
				) ?? -1)
			: -1;
	}, state.open && observe);
	const limited = useClockValue(
		(now) =>
			accountAtLimit([usage?.fiveHour, usage?.weekly], now) ||
			Boolean(
				usageReport &&
					(providerAccountMeter(
						choices.provider,
						usageReport,
						choices.accountId ?? undefined,
						account?.dir,
						now / 1000,
					)?.pct ?? 0) >= 100,
			),
		state.open && observe,
	);

	const offline =
		!backendSetup &&
		choices.hostId !== null &&
		backend.known &&
		backend.runs &&
		!backend.profileId;
	const activeTarget = state.attempt ?? choices;
	const firstLocalChatNoticeKey =
		!activeTarget.hostId && !activeTarget.cloud
			? firstLocalChatDownloadNoticeKey(activeTarget.provider, uiPrefs, agents)
			: undefined;
	return {
		weeklyPercent: weeklyPercent < 0 ? null : weeklyPercent,
		limited,
		offline,
		firstLocalChatNoticeKey,
		...state,
		activeSpaceId,
		initial,
		choices,
		project,
		folder,
		isRepo,
		checkout: chosenCheckout(choices),
		repository,
		backend,
		checkingBackend: choices.hostId !== null && !backend.known,
		backendSetup,
		setupFinished,
		profile,
		backendPermission,
		conversations,
		projects,
		hosts,
		providers,
		installed,
		installedDetected,
		accounts,
		accountChoices,
		models,
		efforts,
		catalog,
		logins,
		environments,
		cloudChoice,
		lead,
		inspectChosenFolder,
		change(patch: Partial<NewAgentChoices>) {
			const { provider, hostId } = { ...choices, ...patch };
			const brings = provider !== choices.provider || hostId !== choices.hostId;
			state.change(brings ? { ...patch, accountId: selectedAccount(provider, hostId) } : patch);
		},
		show(prefill?: QuickDispatchPrefill) {
			const project =
				prefill && projects.find((project) => project.id === prefill.projectId);
			state.show(
				project
					? {
							...initial,
							projectId: project.id,
							hostId: project.sshHostId ?? null,
							accountId: selectedAccount(provider, project.sshHostId ?? null),
						}
					: initial,
				prefill,
			);
			useWindowSidebarStore.getState().setTab("work");
		},
	};
}
