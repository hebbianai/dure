import type { PickDuringCheck } from "./useWorkProviderCheck";
import { useLaunchPermissions } from "@/components/settings/useProviderLaunchDefaultsProjection";
import { providerRoomLabel } from "@/lib/work/launchProviderNotice";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { CloudAlwaysSwitch } from "./CloudAlwaysSwitch";
import { CloudEnvironmentPicker } from "./CloudEnvironmentPicker";
import { cloudWriter } from "@/lib/work/cloudPlace";
import { type ReactNode, useEffect, useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import { AgentLaunchMenu } from "@/components/agents/AgentLaunchMenu";
import { LaunchEffortOptions, LaunchModelList, LaunchOption, LaunchPermissionOptions, LaunchWorkOptions } from "@/components/agents/LaunchMenuOptions";
import { catalogUsageGroups, launchCatalogGroups } from "@/lib/agents/launchCatalogs";
import { type LaunchModelGroup, selectedGroupUsage, workLabel } from "@/lib/agents/launchMenu";
import { catalogEffortOptions, effortLabel } from "@/lib/agents/providerModels";
import type { ProviderRefusalView } from "@/lib/work/providerRefusal";
import { useWorkLaunchMenu, useWorkLevelPreviews } from "./useWorkLaunchMenu";
import { useLaunchCatalogSignIn } from "@/components/agents/useLaunchCatalogSignIn";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import {
	catalogAllowsCustomModel,
	catalogAllowsSignIn,
	providerCatalogStatusText,
} from "@/lib/agents/providerModels";
import { providerCatalogSignIn } from "@/lib/agents/providerSignIn";
import { keepsToSystemLogin } from "@/lib/agents/windowsLimits";
import { launchPermissionDescription } from "@/lib/agents/providerPermissions";
import {
	DropdownMenuSub,
	DropdownMenuSubTrigger,
	DropdownMenuSubContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuItem,
} from "@/components/ui/dropdown-menu";
import {
	launchPermissionLabel,
	permissionModeLabel,
	providerLaunchPermissionOverrides,
	type LaunchPermissionSelection,
} from "@/lib/agents/providerPermissions";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { loginDirectoryAmong } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "@/types";
import { canLaunchProvider, launchPlatform } from "@/lib/agents/providerCatalog";
import {
	remotePermissionSummary,
} from "@/lib/work/workNewRunSummary";
import type { useWorkNew } from "./useWorkNew";
import { useWorkNewStore } from "@/lib/work/workNewStore";

type NewState = ReturnType<typeof useWorkNew>;

function WorkLevelOptions({ commands, state }: { commands: ReturnType<typeof useWorkLaunchMenu>; state: NewState }) {
	const { choices, change } = state;
	const previews = useWorkLevelPreviews(commands, choices);
	return <LaunchWorkOptions level={choices.workLevel?.kind ?? null} previews={previews}
		onSelect={(level) => level ? change({ workLevel: { kind: level } })
			: change({ autoProvider: false, provider: choices.provider, model: null, effort: null })} />;
}

/** The existing launch catalog and login choices, arranged in one menu. */
export function WorkNewRunLine({
	state,
	disabled,
	checking = false,
	refused = false,
	pickDuringCheck,
	menu,
	error,
	workRefusal,
}: {
	state: NewState;
	disabled: boolean;
	checking?: boolean;
	refused?: boolean;
	pickDuringCheck?: PickDuringCheck;
	menu?: { open: boolean; change(open: boolean): void };
	error?: string;
	workRefusal?: ProviderRefusalView;
}) {
	const [accountsOpen, setAccountsOpen] = useState(false);
	const [manageOpen, setManageOpen] = useState(false);
	const commands = useWorkLaunchMenu(state);
	const localSignIn = useSignInDialog();
	const { choices, change, hosts, accountChoices, models, efforts, providers } =
		state;
	const { inheritsBypass, supported } = useLaunchPermissions(state.profile, choices.provider);
	const providerLabel = PROVIDERS[choices.provider].label;
	const platform = launchPlatform(Boolean(choices.hostId || choices.cloud));
	const providerOptions = providers.flatMap((provider) => {
		const installed = state.installed?.includes(provider);
		const disabled = !canLaunchProvider(provider, platform);
		if (disabled && !installed) return [];
		return [{
			value: provider,
			label: PROVIDERS[provider].label,
			disabled,
			description: disabled ? t("work.new.noTurnEndOnWindows") : undefined,
			other: !PROVIDERS[provider].featured && !installed,
		}];
	});
	const catalogStatus = providerCatalogStatusText({
		provider: choices.provider,
		loading: state.catalog.loading,
		error: state.catalog.error,
		failure: state.catalog.failure,
	});
	const allowCustomModel = catalogAllowsCustomModel(
		choices.provider,
		state.catalog.failure,
	);
	const auto = state.auto;
	const kind = auto?.levels ? choices.workLevel?.kind : undefined;
	const pinned = kind ? choices.workLevel?.executionProfile : undefined;
	const pickedProfile = pinned ?? auto?.levelPick?.profile;
	const pickedId = pickedProfile?.kind === "credential_reference" ? pickedProfile.reference_id : choices.accountId;
	const account = accountChoices.find((a) => a.id === pickedId);
	useEffect(() => { setAccountsOpen(false); }, [choices.hostId, choices.provider]);
	const automatic = auto?.enabled || auto?.checkingProfile;
	const cloud = auto?.pending || auto?.missing || (auto?.enabled && !auto.pick)
		? undefined : cloudWriter(choices.provider);
	const environment = state.environments.choices.catalog?.find(
		(item) => item.id === choices.cloud?.environmentId,
	);
	const host =
		hosts.find((host) => host.id === choices.hostId)?.name ??
		t("common.backend.thisComputer");
	const other = useLaunchCatalogSignIn(commands.entries, host, () => state.auto.refreshPreview());
	const signIn = useBackendSignIn({
		provider: choices.provider,
		backend:
			choices.hostId && state.profile
				? {
						profileId: state.profile,
						loginDirectory: (id) =>
							loginDirectoryAmong(
								choices.provider,
								id,
								state.logins.registry?.profiles ?? [],
							),
					}
				: undefined,
		server: host,
		accounts: accountChoices,
	});
	const addAccount = choices.hostId
		? signIn.actions?.add
		: keepsToSystemLogin(choices.provider)
			? undefined
			: () => setManageOpen(true);
	const weekly = state.weeklyPercent;
	const accountName = account
		? accountChoiceLabel(account)
		: t("agents.quickDispatch.defaultAccount");
	const allowSignIn = choices.hostId
		? Boolean(
				signIn.actions?.add &&
					catalogAllowsSignIn(choices.provider, state.catalog.failure, true),
			)
		: catalogAllowsSignIn(choices.provider, state.catalog.failure, false);
	const openCatalogSignIn = () => {
		if (choices.hostId) {
			signIn.actions?.add();
			return;
		}
		void localSignIn.open(
			providerCatalogSignIn(
				choices.provider,
				choices.accountId ?? undefined,
				() => {
					void state.catalog.refresh();
				},
			),
		);
	};
	const activeModel = auto?.levelPick?.model ?? choices.model;
	const modelOption = models.options.find((option) => option.value === activeModel)?.label;
	const model =
		modelOption ?? activeModel ?? providerLabel;
	const effortValue = choices.effort ?? auto?.levelPick?.effort;
	const effort = effortValue ? effortLabel(effortValue) : t("agents.quickDispatch.autoEffort");
	const hasRemoteBackend = Boolean(
		choices.hostId && !choices.cloud && state.profile && state.profile !== "local",
	);
	const remotePermission = hasRemoteBackend
		? state.backendPermission?.state
		: undefined;
	const inheritsBypassHere = !remotePermission && inheritsBypass;
	const permission = automatic ? autoPermission(choices.permission) : choices.permission;
	const looserDefault = inheritsBypassHere || (remotePermission?.status === "ready" &&
		(remotePermission.resolved.mode === "skip_permissions" || remotePermission.resolved.mode === "auto_edit"));
	const inheritOption: RunChoiceOption = (() => {
		if (!remotePermission) {
			return {
				value: "inherit",
				tone: inheritsBypassHere ? "danger" : undefined,
				label: inheritsBypassHere
					? `${launchPermissionLabel("inherit")} · ${launchPermissionLabel("bypass_approvals")}`
					: launchPermissionLabel("inherit"),
				description: launchPermissionDescription("inherit", choices.provider, supported),
			};
		}
		const inherited = remotePermissionSummary("inherit", remotePermission, host);
		const description =
			remotePermission.status === "ready"
				? remotePermission.resolved.origin === "backend_default"
					? t("agents.permission.serverDefaultHint", {
							host,
							mode: permissionModeLabel(remotePermission.resolved.mode),
						})
					: t("agents.permission.serverFallbackHint", {
							host,
							mode: permissionModeLabel(remotePermission.resolved.mode),
						})
				: remotePermission.status === "unreadable"
					? t("agents.permission.serverUnavailableHint", { host })
					: t("agents.permission.serverCheckingHint", { host });
		return {
			value: "inherit",
			label: launchPermissionLabel("inherit"),
			...(inherited ? { triggerLabel: inherited.text } : {}),
			description,
			...(inherited?.tone ? { tone: inherited.tone } : {}),
		};
	})();
	const entries = commands.entries;
	const activeCatalog = entries.find(({ provider, read }) =>
		provider === choices.provider && read.login.referenceId === (pickedId ?? null) &&
		(pickedProfile?.kind !== "credential_reference" || read.login.credentialGeneration === pickedProfile.credential_generation));
	const groups: LaunchModelGroup[] = pickDuringCheck ? [] : providerOptions.flatMap<LaunchModelGroup>(({ value, disabled }) => {
		if (disabled) return [];
		const target = value === choices.provider && !auto?.enabled ? pickedId : state.selectedAccount?.(value, choices.hostId);
		const entry = entries.find((e) => e.provider === value && e.read.login.referenceId === (target ?? null));
		if (entry?.catalog || entry?.failure === "version_unsupported" || entry?.failure === "not_signed_in") {
			return launchCatalogGroups(entry, undefined, Date.now(), !!choices.interactionPreference,
				value === choices.provider && allowSignIn ? openCatalogSignIn : other.action(entry));
		}
		if (value !== choices.provider || (!models.options.length && !allowCustomModel && !allowSignIn)) return [];
		return [{ providerId: value, label: providerLabel, models: models.options,
			catalogIssue: allowCustomModel ? { failure: "version_unsupported", allowCustomModel } :
				allowSignIn ? { failure: "not_signed_in", onSignIn: openCatalogSignIn } : undefined }];
	});
	const selected = activeModel ? { providerId: choices.provider, model: activeModel } : undefined;
	const reading = account?.reading?.usage;
	const currentAccountGroups = selected && reading && catalogUsageGroups({
		providerId: selected.providerId, label: providerLabel, models: [{ value: selected.model, label: model }],
	}, reading, accountName, Date.now());
	const usage = selected && (currentAccountGroups
		? selectedGroupUsage(currentAccountGroups, selected)
		: !kind || activeCatalog ? selectedGroupUsage(groups, selected) : undefined);
	const levelEfforts = activeCatalog?.catalog || kind ? catalogEffortOptions(choices.provider,
		activeCatalog?.catalog?.models ?? state.catalog.catalog?.models ?? [], activeModel) : efforts;
	const name = activeCatalog?.catalog?.models.find((m) => m.value === activeModel)?.displayName ?? model;
	const login = auto?.pick?.notice?.accountName || accountName;
	const accountValue = usage?.accountName ?? login;
	const currentModel = workRefusal && !activeModel ? "" :
		auto?.checkingProfile ? t("work.new.checkingAccounts") : checking || auto?.pending ? t("common.checking") :
		automatic && !kind ? (auto?.pick ? providerLabel : "") : choices.autoProvider && !kind ? "" : name;
	const permissionLabel = permission === "inherit" ? inheritOption.triggerLabel ?? inheritOption.label : launchPermissionLabel(permission);
	const approval = !automatic && remotePermission ? remotePermissionSummary(permission, remotePermission, host) : undefined;
	const danger = permission === "bypass_approvals" || (permission === "inherit" && inheritOption.tone === "danger");
	const permitted = [
		...(automatic ? [] : [inheritOption]),
		...providerLaunchPermissionOverrides(choices.provider).map((value) => ({
			value, label: launchPermissionLabel(value), description: launchPermissionDescription(value, choices.provider, supported),
		})),
	];
	const reports = state.conversations.rows.flatMap(({ agent }) =>
		agent?.profile === state.profile && agent?.session === "live" && agent.app.projectId === choices.projectId
			? [{ value: agent.id, label: agent.app.displayName || agent.app.name }] : []);
	const parent = reports.find((item) => item.value === choices.reportsTo);
	const computer = cloud && choices.cloud ? environment?.name ?? t("work.cloud.on", { name: cloud.name })
		: cloud && choices.cloudIfPossible ? t("work.place.ifPossible", { name: cloud.name }) : host;
	// A kind may pin only a registered login on this computer, with its current generation.
	const loginFor = (accountId: string) => state.logins.registry?.profiles.find((profile) =>
		profile.providerId === choices.provider && profile.referenceId === accountId && profile.credentialGeneration);
	function chooseAccount(accountId: string | null) {
		if (pickDuringCheck) return pickDuringCheck(choices.provider, accountId);
		if (!kind) return change({ accountId, model: null, effort: null });
		if (accountId === null) return change({ workLevel: { kind, providerId: choices.provider,
			executionProfile: { kind: "provider_default" } }, effort: choices.effort });
		const profile = loginFor(accountId);
		if (!profile?.credentialGeneration) return;
		change({ workLevel: { kind, providerId: choices.provider, executionProfile: {
			kind: "credential_reference", reference_id: accountId, credential_generation: profile.credentialGeneration,
		} }, effort: choices.effort });
	}
	const accountContent = <>
		{kind && <LaunchOption label={t("settings.general.defaultProvider.auto")} checked={!pinned}
			onSelect={() => change({ workLevel: { kind }, effort: choices.effort })} />}
		<CredentialAccountMenu
			embedded
			open={accountsOpen}
			onOpenChange={(open) => {
				setAccountsOpen(open);
				if (open) state.logins.retry();
			}}
			onManageAccounts={addAccount}
			signInAgain={signIn.actions?.again}
			loadFailure={
				state.logins.failed
					? {
							message: t("agents.account.hostLoginsFailed", { host }),
							retry: state.logins.retry,
						}
					: undefined
			}
			provider={choices.provider}
			accounts={accountChoices}
			model={activeModel}
			currentAccountId={kind && !pinned ? undefined : pickedId}
			disabled={disabled && !pickDuringCheck}
			hostName={choices.hostId ? host : undefined}
			loading={state.logins.loading}
			checking={state.logins.observing}
			onSwitch={chooseAccount}
			switchUnavailable={kind ? (id) => loginFor(id) ? undefined : t("work.new.providerUnavailable") : undefined}
		/>
	</>;
	const computerContent = <>
		<RunOptions
			value={
				choices.cloud
					? "place:cloud"
					: choices.cloudIfPossible
						? "place:if_possible"
						: choices.hostId
			}
			options={[
				{ value: "", label: t("common.backend.thisComputer") },
				...hosts.map((host) => ({ value: host.id, label: host.name })),
				...(cloud
					? [
							{
								value: "place:cloud",
								label: t("work.cloud.on", { name: cloud.name }),
							},
						]
					: []),
				...(cloud?.decidable
					? [
							{
								value: "place:if_possible",
								label: t("work.place.ifPossible", { name: cloud.name }),
								description: t("work.place.otherwise"),
							},
						]
					: []),
			]}
			onChange={(hostId) =>
				hostId === "place:if_possible"
					? change({ cloudIfPossible: true, hostId: null, placeChosen: true })
					: hostId === "place:cloud"
					? change({
							cloud: { kind: "cloud" },
							placeChosen: true,
							hostId: null,
							model: null,
							effort: null,
							permission: "inherit",
						})
					: !hostId && choices.hostId === null
						? change({ cloud: undefined, cloudIfPossible: undefined, placeChosen: true })
						: change({
							cloud: undefined,
							cloudIfPossible: undefined,
							placeChosen: true,
							hostId: hostId || null,
							projectId: null,
							folderPath: undefined,
							accountId: null,
							model: null,
							effort: null,
						})
			}
			footer={
				choices.cloudIfPossible && (
					<CloudAlwaysSwitch
						choice={state.cloudChoice.choice}
						provider={choices.provider}
						onChanged={async () => {
							const now = await state.cloudChoice.refresh();
							// The repository's own choice takes over from the pick, so it
							// doesn't go along to another project.
							if (now?.clouds.includes(choices.provider) && useWorkNewStore.getState().choices?.cloudIfPossible)
								change({ cloudIfPossible: undefined, placeChosen: undefined });
						}}
					/>
				)
			}
		/>
		{choices.cloud && cloud && (
			<CloudEnvironmentPicker
				place={choices.cloud}
				project={state.project?.name}
				provider={choices.provider}
				key={state.environments.scope}
				loading={state.environments.loading}
				choices={state.environments.choices}
				onChange={(cloud) => change({ cloud })}
			/>
		)}
	</>;
	const providerChoices = (query: string) => {
		const options = providerOptions.filter((option) =>
			!groups.some((group) => group.providerId === option.value && (group.models.length || group.catalogIssue)) &&
			option.label.toLocaleLowerCase().includes(query));
		return options.length ? <RunOptions
			value={auto?.checkingProfile ? "auto" : pickDuringCheck || auto?.missing ? null : automatic ? "auto" : choices.provider}
			options={options}
			onChange={(selection) =>
				pickDuringCheck ? pickDuringCheck(selection as Provider) : change({
					provider: selection as Provider,
					accountId: null,
					model: null,
					effort: null,
					permission: automatic || auto?.missing ? autoPermission(choices.permission) : "inherit",
				})
			}
		/> : null;
	};
	const modelContent = <>
		{!pickDuringCheck && <LaunchModelList groups={groups} fallback={providerChoices} selected={automatic && !kind ? null : selected}
			auto={auto?.checkingProfile || auto?.supported && !auto.missing ? {
				onSelect: () => change({ autoProvider: true }),
				disabled: auto.checkingProfile,
				hint: auto.checkingProfile ? t("common.checking") : !kind && auto.pick ? providerRoomLabel(auto.pick) : undefined,
			} : undefined}
			onSelect={(id, value) => {
				const provider = providers.find((p) => p === id);
				if (provider) change({ provider, model: value, effort: null, autoProvider: false });
			}} />}
		{!pickDuringCheck && catalogStatus && !allowCustomModel && !allowSignIn &&
			<p role="status" className="px-2 py-1 text-meta text-muted-foreground">{catalogStatus}</p>}
		{pickDuringCheck && providerChoices("")}
	</>;
	const beside = auto?.pick?.notice;
	const status = !refused && auto?.missing && !kind ? t("work.new.providerUnknown") : pickDuringCheck ? t("work.new.waitingForAccounts") : error && !refused ?
		[error, t(state.offline ? "work.new.reconnect" : "work.new.reviewOptions")].join(" · ") : undefined;
	return (
		<>
			{status && <span role="status" className="text-meta text-status-warn wrap-anywhere">{status}</span>}
			<AgentLaunchMenu
				surface="new" open={menu?.open}
				disabled={disabled && !pickDuringCheck}
				choice={pickDuringCheck ? null : kind ?? (automatic || choices.autoProvider ? "auto" : null)}
				model={currentModel}
				effort={effortValue ? effort : undefined}
				workRefusal={workRefusal}
				selectedUsage={usage ?? (beside ? { accountName: login, leftPercent: beside.leftPercent } :
					weekly != null ? { accountName: accountValue, leftPercent: 100 - weekly } : undefined)}
				onOpenChange={(open) => {
					menu?.change(open);
					state.catalog.onOpenChange(open);
					if (open && hasRemoteBackend) state.backendPermission?.retry();
					if (!open) { commands.close(); setAccountsOpen(false); }
				}}
				onFieldOpen={(field) => {
					commands.onFieldOpen(field);
					setAccountsOpen(field === "account");
					if (field === "account") state.logins.retry?.();
				}}
				rows={{
					work: auto?.levels && !pickDuringCheck ? {
						value: workLabel(kind ?? null),
						content: <WorkLevelOptions commands={commands} state={state} />,
					} : undefined,
					model: { value: automatic && !kind ? t("settings.general.defaultProvider.auto") : currentModel, content: modelContent },
					effort: !pickDuringCheck && !choices.cloud && (kind || levelEfforts.length > 0 || choices.effort) ? {
						value: kind && !choices.effort && effortValue ? `${t("settings.general.defaultProvider.auto")} · ${effort}` : effort, beside: kind && choices.effort ? effort : undefined,
						content: <LaunchEffortOptions value={choices.effort ?? null} options={levelEfforts}
							auto={{ current: auto?.levelPick?.effort }} onSelect={(effort) => change({ effort })} />,
					} : undefined,
					account: { value: accountValue, beside: pinned || choices.accountChoice === "fixed" ? accountValue : undefined, content: accountContent },
					computer: pickDuringCheck ? undefined : {
						value: computer, beside: choices.hostId || choices.cloud || choices.cloudIfPossible ? computer : undefined, content: computerContent,
					},
					permissions: !pickDuringCheck && !choices.cloud ? {
						value: approval?.text ?? permissionLabel, danger, beside: approval?.text ?? (danger ? permissionLabel : undefined),
						content: <>
							<LaunchPermissionOptions value={permission} options={permitted}
								onSelect={(permission) => change({ permission: permission as LaunchPermissionSelection })} />
							{automatic && permission === "require_approvals" && looserDefault &&
								<p className="px-2 pb-1.5 text-xs text-muted-foreground">{t("work.new.autoApprovals")}</p>}
						</>,
					} : undefined,
					reportsTo: !pickDuringCheck && reports.length ? {
						value: parent?.label ?? t("work.new.nobody"), beside: parent?.label,
						content: <RunOptions value={choices.reportsTo} options={[{ value: "", label: t("work.new.nobody") }, ...reports]}
							onChange={(reportsTo) => change({ reportsTo: reportsTo || null })} />,
					} : undefined,
				}}
				footer={state.offline && <DropdownMenuItem onSelect={() => state.backend.retry()}>{t("work.new.reconnect")}</DropdownMenuItem>}
			/>
			{manageOpen && <AccountsDialog onClose={() => setManageOpen(false)} />}
			{signIn.dialog}
			{localSignIn.dialog}
			{other.dialog}
		</>
	);
}

interface RunChoiceOption {
	value: string;
	label: string;
	disabled?: boolean;
	other?: boolean;
	triggerLabel?: string;
	description?: string;
	tone?: "danger";
}

function RunOptions({
	value,
	options,
	onChange,
	footer,
}: {
	value: string | null;
	options: readonly RunChoiceOption[];
	onChange(value: string): void;
	/** Below the options, for the picked one. */
	footer?: ReactNode;
}) {
	const others = options.filter(option => option.other);
	return (
		<>
				<DropdownMenuRadioGroup value={value ?? ""} onValueChange={onChange}>
					{options.filter(option => !option.other).map((option) => (
						<DropdownMenuRadioItem
							key={option.value}
							disabled={option.disabled}
							value={option.value}
							className={cn(
								option.description && "items-start whitespace-normal",
								option.disabled && option.description && "text-muted-foreground data-disabled:opacity-100",
								option.tone === "danger" &&
									"text-destructive focus:text-destructive",
							)}
						>
							{option.description ? (
								<span className="flex min-w-0 flex-col">
									<span>{option.label}</span>
									<span className="text-meta whitespace-normal text-muted-foreground">
										{option.description}
									</span>
								</span>
							) : (
								option.label
							)}
						</DropdownMenuRadioItem>
					))}
					{others.length > 0 && (
						<DropdownMenuSub>
							<DropdownMenuSubTrigger>{t("work.new.otherAgents")}</DropdownMenuSubTrigger>
							<DropdownMenuSubContent collisionPadding={8} className="max-h-[min(24rem,var(--radix-dropdown-menu-content-available-height))] overflow-y-auto">
								{others.map(option => (
									<DropdownMenuRadioItem key={option.value} value={option.value}>
										{option.label}
									</DropdownMenuRadioItem>
								))}
							</DropdownMenuSubContent>
						</DropdownMenuSub>
					)}
				</DropdownMenuRadioGroup>
				{footer}
		</>
	);
}
