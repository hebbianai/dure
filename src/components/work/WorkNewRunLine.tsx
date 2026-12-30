import type { PickDuringCheck } from "./useWorkProviderCheck";
import { useLaunchPermissions } from "@/components/settings/useProviderLaunchDefaultsProjection";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { CloudAlwaysSwitch } from "./CloudAlwaysSwitch";
import { CloudEnvironmentPicker } from "./CloudEnvironmentPicker";
import { cloudWriter } from "@/lib/work/cloudPlace";
import { type ReactNode, useEffect, useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import {
	CustomModelDialog,
	CustomModelMenuFooter,
	SignInMenuFooter,
} from "@/components/agents/CustomModelDialog";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { AgentLaunchSelectionPicker } from "@/components/agents/AgentLaunchSelectionControls";
import { Cpu, Gauge } from "lucide-react";
import { ProjectRepositoryNotice } from "@/components/agents/ProjectRepositoryNotice";
import {
	catalogAllowsCustomModel,
	catalogAllowsSignIn,
	providerCatalogStatusText,
} from "@/lib/agents/providerModels";
import { providerCatalogSignIn } from "@/lib/agents/providerSignIn";
import { keepsToSystemLogin } from "@/lib/agents/windowsLimits";
import { launchPermissionDescription } from "@/lib/agents/providerPermissions";
import { ChevronDown } from "lucide-react";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
	DropdownMenuSub,
	DropdownMenuSubTrigger,
	DropdownMenuSubContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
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
import { agentsWorkingIn, withCheckout } from "@/lib/work/newAgentCheckout";
import {
	buildWorkNewRunSummary,
	remotePermissionSummary,
} from "@/lib/work/workNewRunSummary";
import { readWorkRowName } from "@/lib/work/workRows";
import type { useWorkNew } from "./useWorkNew";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { WorkNewPlaceMenu } from "./WorkNewPlaceMenu";

type NewState = ReturnType<typeof useWorkNew>;

/** The existing launch catalog and login choices, arranged in one menu. */
export function WorkNewRunLine({
	state,
	disabled,
	checking = false,
	refused = false,
	pickDuringCheck,
	menu,
	error,
	onFolder,
}: {
	state: NewState;
	disabled: boolean;
	checking?: boolean;
	refused?: boolean;
	pickDuringCheck?: PickDuringCheck;
	menu?: { open: boolean; change(open: boolean): void };
	error?: string;
	onFolder(): void;
}) {
	const [accountsOpen, setAccountsOpen] = useState(false);
	const [manageOpen, setManageOpen] = useState(false);
	const [customModelOpen, setCustomModelOpen] = useState(false);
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
	useEffect(() => {
		if (disabled) setCustomModelOpen(false);
	}, [disabled]);
	useEffect(() => {
		void choices.provider;
		void choices.hostId;
		void choices.cloud;
		setCustomModelOpen(false);
	}, [choices.provider, choices.hostId, choices.cloud]);
	const account = accountChoices.find(
		(account) => account.id === choices.accountId,
	);
	const auto = state.auto;
	const automatic = auto?.enabled || auto?.checkingProfile;
	const cloud = auto?.pending || auto?.missing || (auto?.enabled && !auto.pick)
		? undefined : cloudWriter(choices.provider);
	const environment = state.environments.choices.catalog?.find(
		(item) => item.id === choices.cloud?.environmentId,
	);
	const host =
		hosts.find((host) => host.id === choices.hostId)?.name ??
		t("common.backend.thisComputer");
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
	const modelOption = models.options.find(
		(option) => option.value === choices.model,
	)?.label;
	const model =
		modelOption ?? choices.model ?? t("agents.quickDispatch.autoModel");
	const effortOption = efforts.find(
		(option) => option.value === choices.effort,
	)?.label;
	const effort =
		effortOption ?? choices.effort ?? t("agents.quickDispatch.autoEffort");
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
	const parts = buildWorkNewRunSummary({
		suggestion: auto?.pick,
		provider: choices.provider,
		hostId: choices.hostId,
		hostName: host,
		hasRemoteHosts: hosts.length > 0,
		cloud: choices.cloud,
		cloudIfPossible: choices.cloudIfPossible,
		environmentName: environment?.name,
		isRepo: state.isRepo,
		checkout: state.checkout,
		accountId: choices.accountId,
		accountChoices,
		weeklyPercent: weekly,
		model: choices.model,
		modelLabel: modelOption,
		effort: choices.effort,
		effortLabel: effortOption,
		permission: inheritsBypassHere && permission === "inherit" ? "bypass_approvals" : permission,
		remotePermission: auto?.enabled ? undefined : remotePermission,
	});
	return (
		<>
			<DropdownMenu
				open={menu?.open}
				onOpenChange={(open) => {
					menu?.change(open);
					state.catalog.onOpenChange(open);
					if (open && hasRemoteBackend) {
						state.backendPermission?.retry();
					}
				}}
			>
				<DropdownMenuTrigger asChild>
					<button
						type="button"
						disabled={disabled && !pickDuringCheck}
						className="ml-auto flex min-w-0 items-end gap-x-1 rounded-md px-1 py-1 text-meta text-muted-foreground hover:bg-glass-tint-hover"
						aria-label={t("work.new.runSettings")}
					>
						{pickDuringCheck ? (
							<span role="status" className="text-end">{t("work.new.waitingForAccounts")}</span>
						) : refused ? (
							<span>{t("settings.general.defaultProvider.auto")}</span>
						) : auto?.pending && automatic ? (
							<span role="status" className="text-end">{t("work.new.checkingAccounts")}</span>
						) : checking || auto?.pending ? (
							<span role="status">{t("common.checking")}</span>
						) : auto?.missing ? (
							<span role="status" className="text-status-warn">{t("work.new.providerUnknown")}</span>
						) : error ? (
							<span role="status" className="text-status-warn">
								{error} ·{" "}
								{t(
									state.offline
										? "work.new.reconnect"
										: "work.new.reviewOptions",
								)}
							</span>
						) : (automatic || choices.autoProvider) && !auto?.pick ? (
							<span>{t("settings.general.defaultProvider.auto")}</span>
						) : (
							<span className="flex min-w-0 flex-wrap justify-end gap-x-1">
								{parts.map((part, index) => (
									<span
										key={part.key}
										className="max-w-full text-right [overflow-wrap:anywhere]"
									>
										<span
											className={cn(
												part.tone === "danger" && "text-destructive",
											)}
										>
											{part.text}
										</span>
										{index < parts.length - 1 && <span aria-hidden="true"> ·</span>}
									</span>
								))}
							</span>
						)}
						<ChevronDown aria-hidden="true" className="mb-0.5 size-3 shrink-0" />
					</button>
				</DropdownMenuTrigger>
				<DropdownMenuContent
					align="end"
					className="w-max min-w-80 max-w-[min(28rem,calc(100vw-2rem))]"
				>
					{!pickDuringCheck && <>
					{state.offline && (
						<DropdownMenuItem onSelect={() => state.backend.retry()}>
							{t("work.new.reconnect")}
						</DropdownMenuItem>
					)}
					<RunChoice
						label={t("work.new.computer")}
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
					</>}
					<RunChoice
						label={t("common.provider")}
						value={auto?.checkingProfile ? "auto" : pickDuringCheck || auto?.missing ? null : automatic ? "auto" : choices.provider}
						options={[
							...(auto?.checkingProfile
								? [{ value: "auto", label: t("settings.general.defaultProvider.auto"), description: t("common.checking"), disabled: true }]
								: !pickDuringCheck && auto?.supported && !auto.missing
								? [{ value: "auto", label: t("settings.general.defaultProvider.auto") }] : []),
							...providerOptions,
						]}
						onChange={(selection) =>
							pickDuringCheck ? pickDuringCheck(selection as Provider) : selection === "auto" ? change({ autoProvider: true }) : change({
								provider: selection as Provider,
								accountId: null,
								model: null,
								effort: null,
								permission: automatic || auto?.missing ? autoPermission(choices.permission) : "inherit",
							})
						}
					/>
					{(pickDuringCheck || (!automatic && !auto?.missing)) && <CredentialAccountMenu
						submenu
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
						currentAccountId={choices.accountId}
						disabled={disabled && !pickDuringCheck}
						hostName={choices.hostId ? host : undefined}
						loading={state.logins.loading}
						checking={state.logins.observing}
						onSwitch={(accountId) =>
							pickDuringCheck ? pickDuringCheck(choices.provider, accountId) : change({ accountId, model: null, effort: null })
						}
						trigger={
							<span className="flex w-full items-center gap-2 px-2 py-1.5 text-xs">
								<span className="flex-1 text-left">
									{pickDuringCheck && `${providerLabel} · `}{t("work.new.account")}
								</span>
								<span className="text-muted-foreground">{accountName}</span>
							</span>
						}
					/>}
					{!pickDuringCheck && <>
					{!choices.cloud && !auto?.missing && (!automatic || auto?.pick) && (
						<>
							<AgentLaunchSelectionPicker
								submenu
								label={t("agents.chat.modelLabel")}
								display={model}
								status={catalogStatus}
								footer={
									(allowCustomModel || allowSignIn) && (
										<>
											{allowCustomModel && (
												<CustomModelMenuFooter
													submenu
													onSelect={() => setCustomModelOpen(true)}
												/>
											)}
											{allowSignIn && (
												<SignInMenuFooter
													submenu
													providerLabel={providerLabel}
													onSelect={openCatalogSignIn}
												/>
											)}
										</>
									)
								}
								onOpenChange={state.catalog.onOpenChange}
								icon={<Cpu />}
								reveal={0}
								checkedValue={choices.model}
								options={[
									{ value: null, label: t("agents.quickDispatch.autoModel") },
									...models.options,
								]}
								disabled={disabled}
								onSelect={(model) => change({ model, effort: null })}
							/>
							{!automatic && <AgentLaunchSelectionPicker
								submenu
								label={t("agents.chat.effortLabel")}
								display={effort}
								status={catalogStatus}
								onOpenChange={state.catalog.onOpenChange}
								icon={<Gauge />}
								reveal={0}
								checkedValue={choices.effort}
								options={[
									{ value: null, label: t("agents.quickDispatch.autoEffort") },
									...efforts,
								]}
								disabled={disabled}
								onSelect={(effort) => change({ effort })}
							/>}
							<RunChoice
								label={t("agents.chat.permissionLabel")}
								value={permission}
								options={[
									...(automatic ? [] : [inheritOption]),
									...providerLaunchPermissionOverrides(choices.provider).map(
										(value) => ({
											value,
											label: launchPermissionLabel(value),
											description: launchPermissionDescription(
												value,
												choices.provider,
												supported,
											),
											...(value === "bypass_approvals"
												? { tone: "danger" as const }
												: {}),
										}),
									),
								]}
								onChange={(permission) =>
									change({
										permission: permission as LaunchPermissionSelection,
									})
								}
							/>
							{automatic && permission === "require_approvals" && looserDefault && (
								<p className="px-2 pb-1.5 text-xs text-muted-foreground">
									{t("work.new.autoApprovals")}
								</p>
							)}
							<DropdownMenuSeparator />
							<DropdownMenuItem onSelect={onFolder}>
								{t("work.new.folder")}
							</DropdownMenuItem>
							{state.folder && (
								<div className="px-2 empty:hidden">
									<ProjectRepositoryNotice {...state.repository} />
								</div>
							)}
							{state.folder && state.isRepo && (
								<WorkNewPlaceMenu
									folder={state.folder}
									hosts={hosts}
									checkout={state.checkout}
									agentsIn={(path) =>
										agentsWorkingIn(path, state.conversations.rows, state.profile).map(
											readWorkRowName,
										)
									}
									onChange={(checkout) => change(withCheckout(choices, checkout))}
								/>
							)}
						</>
					)}
					<DropdownMenuSeparator />
					<RunChoice
						label={t("work.new.reportsTo")}
						value={choices.reportsTo}
						options={[
							{ value: "", label: t("work.new.nobody") },
							...state.conversations.rows.flatMap((row) =>
								row.agent &&
								row.agent.profile === state.profile &&
								row.agent.session === "live"
									? [
											{
												value: row.agent.id,
												label: row.agent.app.displayName || row.agent.app.name,
											},
										]
									: [],
							),
						]}
						onChange={(reportsTo) => change({ reportsTo: reportsTo || null })}
					/>
					</>}
				</DropdownMenuContent>
			</DropdownMenu>
			{manageOpen && <AccountsDialog onClose={() => setManageOpen(false)} />}
			{signIn.dialog}
			{localSignIn.dialog}
			<CustomModelDialog
				open={customModelOpen}
				providerLabel={providerLabel}
				value={choices.model ?? ""}
				onOpenChange={setCustomModelOpen}
				onSave={(model) => change({ model, effort: null })}
			/>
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

function RunChoice({
	label,
	value,
	options,
	onChange,
	footer,
}: {
	label: string;
	value: string | null;
	options: readonly RunChoiceOption[];
	onChange(value: string): void;
	/** Below the options, for the picked one. */
	footer?: ReactNode;
}) {
	const selected = options.find((option) => option.value === (value ?? ""));
	const others = options.filter(option => option.other);
	const hasDescriptions = options.some((option) => option.description);
	return (
		<DropdownMenuSub>
			<DropdownMenuSubTrigger>
				<span className="shrink-0">{label}</span>
				<span
					className={cn(
						"ml-3 min-w-0 flex-1 truncate text-right",
						selected?.tone === "danger"
							? "text-destructive"
							: "text-muted-foreground",
					)}
				>
					{selected?.triggerLabel ?? selected?.label}
				</span>
			</DropdownMenuSubTrigger>
			<DropdownMenuSubContent
				collisionPadding={8}
				className={cn(
					"max-h-(--radix-dropdown-menu-content-available-height) overflow-y-auto",
					hasDescriptions && "w-max min-w-44 max-w-[min(22rem,calc(100vw-2rem))]",
				)}
			>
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
			</DropdownMenuSubContent>
		</DropdownMenuSub>
	);
}
