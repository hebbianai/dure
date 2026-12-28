import {
	Clock3,
	Cpu,
	Gauge,
	Shield,
	TriangleAlert,
	X,
} from "lucide-react";
import {
	type ReactElement,
	type ReactNode,
	useEffect,
	useRef,
	useState,
} from "react";
import {
	CustomModelDialog,
	CustomModelMenuFooter,
	ENTER_MODEL_VALUE,
	SIGN_IN_VALUE,
	SignInMenuFooter,
} from "@/components/agents/CustomModelDialog";
import {
	CHECK_FOR_UPDATES_VALUE,
	ModelRuntimeFooter,
} from "@/components/agents/ModelRuntimeFooter";
import type { AgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { useModelQuotaNote } from "@/components/agents/useModelQuotaNote";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuTrigger,
	DropdownMenuSub,
	DropdownMenuSubTrigger,
	DropdownMenuSubContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
} from "@/components/ui/dropdown-menu";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import {
	DETAIL_FOLDED,
	DETAIL_REVEAL,
	type ToolbarControlReveal,
} from "@/components/ui/toolbar-control";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import {
	type AgentLaunchSelectionSurface,
	agentLaunchSelectionCommandRunner,
	agentLaunchSelectionPresentation,
	nextTurnPresentation,
} from "@/lib/agents/agentLaunchSelectionSurface";
import type {
	AgentRuntimeLaunchFailure,
	AgentRuntimeLaunchSelectionView,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentRuntimeSettingActions } from "@/lib/agents/agentRuntimeSettingActions";
import type { ObservedTurnSettings } from "@/lib/agents/chat/observedRuntimeFacts";
import { credentialSwitchFailureClause } from "@/lib/agents/credentialSwitchFailureDescription";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import {
	type LaunchRuntime,
	launchRuntimeVersion,
} from "@/lib/agents/providerModelRequirements";
import { permissionModeLabel } from "@/lib/agents/providerPermissions";
import {
	catalogAllowsCustomModel,
	catalogAllowsSignIn,
	humanizeModelId,
	type ObservedProviderModelV1,
	providerCatalogStatusText,
} from "@/lib/agents/providerModels";
import { providerCatalogSignIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { cn } from "@/lib/utils";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

export function AgentLaunchSelectionPicker({
	submenu = false,
	label,
	display,
	icon,
	tone,
	reveal,
	checkedValue,
	options,
	disabled,
	onSelect,
	open,
	onOpenChange,
	status,
	effect,
	footer,
	warning,
	waiting,
}: {
	submenu?: boolean;
	label: string;
	display: string;
	icon: ReactElement;
	tone?: "danger";
	reveal: ToolbarControlReveal;
	checkedValue: string | null;
	options: readonly {
		value: string | null;
		label: string;
		tone?: "danger";
		unavailableReason?: string;
		/** In a menu whose `effect` is taken without a restart, this pick
		 * restarts the agent. */
		restarts?: true;
		/** Why, where a person can't see it, said in the option's tooltip. */
		restartsBecause?: string;
	}[];
	disabled: boolean;
	onSelect: (next: string | null) => void;
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
	status?: string;
	/** What a pick does to the running agent, said before it is made. */
	effect?: string;
	/** Rendered after the options, inside the menu. */
	footer?: ReactNode;
	/** Why the selection may not run now: the pill marks it, and the menu
	 * says why as its first row, above any long list of options. */
	warning?: string;
	/** When the selection starts to run: the pill marks it waiting. */
	waiting?: string;
}) {
	const title = display === label ? label : `${label}: ${display}`;
	const note = warning ?? waiting;
	const content = (
		<>
			{warning && (
				<p role="note" className="px-2 py-1 text-xs text-status-warn">
					{warning}
				</p>
			)}
			{waiting && (
				<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
					{waiting}
				</p>
			)}
			{status && (
				<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
					{status}
				</p>
			)}
			{effect && (
				// As wide as the options, never wider, and never so narrow that
				// it wraps word by word.
				<p className="min-w-64 px-2 py-1 text-xs text-muted-foreground [contain:inline-size]">
					{effect}
				</p>
			)}
			{options.map((option) =>
				submenu ? (
					<DropdownMenuRadioItem
						key={option.value ?? ""}
						value={option.value ?? ""}
						disabled={option.unavailableReason !== undefined}
						title={option.unavailableReason ?? option.restartsBecause}
						className={
							option.tone === "danger" ? "text-destructive" : undefined
						}
					>
						<span className="flex flex-col">
							<span>{option.label}</span>
							{option.unavailableReason && (
								<span className="text-meta text-muted-foreground">
									{option.unavailableReason}
								</span>
							)}
						</span>
					</DropdownMenuRadioItem>
				) : (
					<SelectOption
						key={
							option.value === null
								? "selection:null"
								: `selection:${option.value}`
						}
						value={option.value ?? ""}
						className={
							option.tone === "danger" ? "text-destructive" : undefined
						}
						disabled={option.unavailableReason !== undefined}
						description={option.unavailableReason}
						title={
							option.restarts && option.unavailableReason === undefined
								? option.restartsBecause
								: undefined
						}
						trailing={
							option.restarts && option.unavailableReason === undefined
								? t("agents.runtime.optionRestarts")
								: undefined
						}
					>
						{option.label}
					</SelectOption>
				),
			)}
		</>
	);
	if (submenu)
		return (
			<DropdownMenuSub open={open} onOpenChange={onOpenChange}>
				<DropdownMenuSubTrigger disabled={disabled}>
					<span className="flex-1">{label}</span>
					<span className="ml-3 max-w-40 truncate text-muted-foreground">
						{display}
					</span>
				</DropdownMenuSubTrigger>
				<DropdownMenuSubContent className="w-max min-w-44 max-w-80">
					<DropdownMenuRadioGroup
						value={checkedValue ?? ""}
						onValueChange={(next) => onSelect(next || null)}
					>
						{content}
					</DropdownMenuRadioGroup>
					{footer}
				</DropdownMenuSubContent>
			</DropdownMenuSub>
		);
	return (
		<SelectField
			aria-label={note ? `${label}: ${note}` : label}
			title={note ? `${title} · ${note}` : title}
			value={checkedValue ?? ""}
			onValueChange={(next) => onSelect(next || null)}
			open={open}
			onOpenChange={onOpenChange}
			disabled={disabled}
			leadingIcon={
				warning ? (
					<TriangleAlert
						aria-hidden="true"
						className="size-3.5 shrink-0 text-status-warn"
					/>
				) : waiting ? (
					<Clock3 aria-hidden="true" className="size-3.5 shrink-0" />
				) : (
					icon
				)
			}
			display={display}
			toolbar={{ label, reveal, tone }}
		>
			{content}
			{footer}
		</SelectField>
	);
}

interface AgentLaunchSelectionOwnerOptions {
	provider: Provider;
	/** What runs this launch's model; a Chat compares the catalog with its
	 * runtime's version. */
	runtime: LaunchRuntime;
	/** The launch selection this surface owns; none offers no pills. */
	launch: AgentRuntimeLaunchSelectionView | undefined;
	observedModel?: string | null;
	catalog?: readonly ObservedProviderModelV1[] | null;
	catalogSource?: ProviderCatalogSource;
	/** Nothing can change now. */
	busy: boolean;
	/** A turn runs or is being sent: a change that restarts the runtime
	 * waits, and so does every change unless the runtime takes it. */
	turnRunning?: boolean;
	/** What the runtime says it runs, when it takes a named model and effort
	 * from its next turn (#2718). */
	turnSettings?: ObservedTurnSettings | null;
	/** The Agent's Dure account, whose usage reading may say the chosen
	 * model's quota is used up. */
	account?: AccountProfile;
}

/** The launch pills of the surface that owns an Agent's launch selection.
 * Its menus and its `settings.*` pane actions are composed from one provider
 * catalog, and selections derive their complete target from the controller's
 * action-time source snapshot, never from an unloaded pane projection. While
 * `busy` it refuses picks, and says so: its presentation tells the surfaces
 * that follow it to lock their pills, and a pick that reached it anyway, as
 * one sent just as it got busy, shows as refused. That stays with the
 * selection it refused a change to: the next command, a dismiss, a switch
 * that lands from anywhere or a launch error ends it. */
export function useAgentLaunchSelectionOwner({
	provider,
	runtime,
	launch,
	observedModel = null,
	catalog = null,
	catalogSource,
	busy: ownerBusy,
	turnRunning = false,
	turnSettings = null,
	account,
}: AgentLaunchSelectionOwnerOptions): AgentLaunchSelectionSurface | undefined {
	// Nor before what a pick would change is read (#4418).
	const busy = ownerBusy || launch?.unread === true;
	const discovered = useProviderCatalog(catalogSource);
	const modelQuotaNote = useModelQuotaNote(
		provider,
		account,
		// A pending selection counts whole: one back to Auto reads no group.
		launch?.pending ? launch.pending.selection.model : (launch?.model ?? null),
	);
	const [refusal, setRefusal] = useRuntimeOwnedValue<AgentRuntimeLaunchFailure>(
		[launch?.ownerKey, launch?.selectionRevision, launch?.error]
			.map((part) => part ?? "")
			.join("\u0000"),
	);
	const models =
		discovered.catalog?.models ?? (discovered.error ? [] : (catalog ?? []));
	const confirmationModels = catalog && catalog.length > 0 ? catalog : models;
	const nextTurn = launch
		? nextTurnPresentation(launch, turnSettings, {
				provider,
				models: confirmationModels,
				turnRunning,
			})
		: undefined;
	const allowCustomModel = catalogAllowsCustomModel(
		provider,
		discovered.failure,
	);
	const isRemote =
		catalogSource?.profileId !== undefined &&
		catalogSource.profileId !== LOCAL_BACKEND_PROFILE;
	const allowSignIn =
		!isRemote && catalogAllowsSignIn(provider, discovered.failure, false);
	const settings = launch
		? agentRuntimeSettingActions({
				provider,
				launch,
				models,
				runtimeVersion: launchRuntimeVersion(discovered.catalog, runtime),
				observedModel,
				busy,
				turnRunning,
				takesTurnSettings: nextTurn !== undefined,
				allowCustomModel,
				refreshCatalog: catalogSource ? discovered.refresh : undefined,
			})
		: undefined;
	usePaneActions(
		launch?.ownerKey,
		launch?.paneId && settings
			? { paneId: launch.paneId, actions: settings.actions }
			: undefined,
	);
	if (!launch || !settings) return undefined;
	const run = agentLaunchSelectionCommandRunner(settings, launch);
	return {
		presentation: agentLaunchSelectionPresentation({
			// Newer than any launch error it shares the place with.
			launch: refusal
				? { ...launch, error: refusal.detail, errorMessage: refusal.message }
				: launch,
			settings,
			observedModel,
			modelQuotaNote,
			nextTurn,
			// A turn holds every pick of a runtime that can't take one from
			// its next turn, here and where the pills are followed.
			busy: busy || (turnRunning && nextTurn === undefined),
			catalog: {
				offered: catalogSource !== undefined,
				status: discovered.loading
					? "loading"
					: discovered.error
						? "failed"
						: "idle",
				provider,
				...(discovered.failure !== undefined
					? { failure: discovered.failure }
					: {}),
				...(allowCustomModel ? { allowCustomModel: true as const } : {}),
				...(allowSignIn ? { allowSignIn: true as const } : {}),
				...(allowSignIn && account ? { signInAccountId: account.id } : {}),
			},
		}),
		run: async (command) => {
			setRefusal(undefined);
			// Dismissed, it gives the place back to what it covered.
			if (command.kind === "dismiss_error" && refusal) return;
			const failure = await run(command);
			if (failure) setRefusal(failure);
		},
	};
}

/** What went wrong with the launch settings, read whole on a line of its own
 * above the pills, at their scale: the rows that hold the pills, a composer's
 * and a pane toolbar's, wrap, and it starts where they do. */
function LaunchFailureLine({
	text,
	detail,
	children,
}: {
	text: string;
	detail?: string;
	children: ReactNode;
}) {
	return (
		<div className="order-first flex min-w-0 basis-full items-start gap-0.5 pl-1 [justify-content:inherit]">
			<ErrorText className="min-w-0 break-words text-[0.85em] leading-5" title={detail}>
				{text}
			</ErrorText>
			{children}
		</div>
	);
}

/** Renders launch pills from a surface's presentation, wherever its commands
 * run: in this window for the owner, or in the source pane's window for an
 * Agent's large window. */
export function AgentLaunchSelectionSurfaceControls({
	surface: { presentation: launch, run },
	busy,
	className,
	presentation,
	modelPickerRequest = 0,
}: {
	surface: AgentLaunchSelectionSurface;
	busy: boolean;
	className?: string;
	presentation?: AgentLaunchControlsPresentation;
	modelPickerRequest?: number;
}): ReactElement {
	const [modelMenuOpen, setModelMenuOpen] = useState(false);
	const [effortMenuOpen, setEffortMenuOpen] = useState(false);
	const [permissionMenuOpen, setPermissionMenuOpen] = useState(false);
	const [customModelOpen, setCustomModelOpen] = useState(false);
	const signInDialog = useSignInDialog();
	const handledModelPickerRequest = useRef(modelPickerRequest);
	const runRef = useRef(run);
	runRef.current = run;
	useEffect(() => {
		if (modelPickerRequest === handledModelPickerRequest.current) return;
		handledModelPickerRequest.current = modelPickerRequest;
		setModelMenuOpen(true);
		void runRef.current({ kind: "load_catalog" });
	}, [modelPickerRequest]);
	// A menu left open would offer picks the owner now refuses.
	useEffect(() => {
		if (!busy) return;
		setModelMenuOpen(false);
		setEffortMenuOpen(false);
		setPermissionMenuOpen(false);
		setCustomModelOpen(false);
	}, [busy]);
	const loadCatalogOnOpen = (open: boolean) => {
		if (open) void run({ kind: "load_catalog" });
	};
	// What the waiting change says of itself: that it applies after the
	// response, or why it ended without applying.
	const pendingWords = launch.pending
		? launch.pending.error
			? t("agents.runtime.pendingSettingsFailed", {
					error: credentialSwitchFailureClause(launch.pending.error),
				})
			: t("agents.runtime.settingsPending")
		: undefined;
	const catalogProvider = launch.catalog.provider;
	const catalogProviderLabel = catalogProvider
		? PROVIDERS[catalogProvider].label
		: t("common.provider");
	const catalogStatus = providerCatalogStatusText({
		provider: catalogProvider,
		loading: launch.catalog.status === "loading",
		error: launch.catalog.status === "failed",
		failure: launch.catalog.failure,
	});
	const openCatalogSignIn = () => {
		if (!catalogProvider) return;
		void signInDialog.open(
			providerCatalogSignIn(
				catalogProvider,
				launch.catalog.signInAccountId,
				() => {
					void run({ kind: "load_catalog" });
				},
			),
		);
	};
	const pill = (
		id: "launch-model" | "launch-effort" | "launch-permissions",
		node: ReactElement,
	) =>
		presentation === undefined
			? node
			: presentation.hidden.has(id)
				? null
				: presentation.slot(id, node);
	const {
		modelOptions,
		modelRuntimeNote,
		modelQuotaNote,
		effortOptions,
		permissionOptions,
		observedModel,
		nextTurn,
		restartsAfterTurn,
	} = launch;
	const selection = launch.pending
		? { ...launch.pending.selection, loaded: true }
		: launch;
	// On a runtime that takes a named model and effort from its next turn,
	// Auto restarts it, from a named value: during a turn it waits.
	const auto = (label: string, current: string | null) => ({
		value: null,
		label,
		...(restartsAfterTurn !== undefined
			? { unavailableReason: restartsAfterTurn }
			: nextTurn && selection.loaded && current !== null
				? { restarts: true as const }
				: {}),
	});
	const selectedEffort = effortOptions.find(
		(option) => option.value === selection.effort,
	);
	const selectedEffortLabel = selectedEffort?.label ?? selection.effort;
	// A named model restarts a runtime that takes the others from its next
	// turn only when it has no option for the effort it runs at, which then
	// goes back to Auto (`inPlace`).
	const selectableModelOptions = [
		auto(t("agents.quickDispatch.autoModel"), selection.model),
		...modelOptions.map((option) =>
			option.restarts && selectedEffortLabel !== null
				? {
						...option,
						restartsBecause: t("agents.runtime.optionRestartsEffort", {
							effort: selectedEffortLabel,
						}),
					}
				: option,
		),
	];
	const selectableEffortOptions = [
		auto(t("agents.quickDispatch.autoEffort"), selection.effort),
		...effortOptions,
	];
	// What a pick does, said in its menu before it is made (#2718): the
	// conversation continues only where the pane records the one it resumes.
	const restarts = launch.keepsConversation
		? t("agents.runtime.pickRestarts")
		: t("agents.runtime.pickRestartsAgent");
	const turnSettingEffect = nextTurn
		? nextTurn.appliesMidTurn
			? t("agents.runtime.pickAppliesNextStep")
			: t("agents.runtime.pickAppliesNextTurn")
		: restarts;
	// A pick waiting, running or refused says where it stands instead.
	const effectBeside = (unconfirmed: boolean | undefined) =>
		unconfirmed ? undefined : turnSettingEffect;
	// A pick the runtime hasn't said it runs: when it runs, or that it
	// didn't take, which the pill marks as a selection that doesn't run.
	const midTurnWaiting =
		nextTurn?.state === "next_turn" && nextTurn.appliesMidTurn === true;
	const pickNote = nextTurn
		? midTurnWaiting
			? t("agents.runtime.fromNextStep")
			: {
					next_turn: t("agents.runtime.fromNextTurn"),
					this_turn: t("agents.runtime.fromThisTurn"),
					not_taken: t("agents.runtime.pickNotTaken"),
				}[nextTurn.state]
		: undefined;
	const pickNotTaken = nextTurn?.state === "not_taken";
	const pickWaiting = (unconfirmed: boolean | undefined) =>
		unconfirmed && !pickNotTaken ? pickNote : undefined;
	const pickRefused = (unconfirmed: boolean | undefined) =>
		unconfirmed && pickNotTaken ? pickNote : undefined;

	const selectedModel = modelOptions.find(
		(option) => option.value === selection.model,
	);
	const modelDisplay = selection.loaded
		? (selectedModel?.label ??
			(selection.model !== null
				? humanizeModelId(selection.model)
				: observedModel !== null
					? humanizeModelId(observedModel)
					: t("agents.quickDispatch.autoModel")))
		: observedModel !== null
			? humanizeModelId(observedModel)
			: // Until anything is known the pill reads as its
				// label; a bare dash is not a menu.
				t("agents.chat.modelLabel");
	const effortDisplay = selection.loaded
		? (selectedEffort?.label ??
			selection.effort ??
			t("agents.quickDispatch.autoEffort"))
		: t("agents.chat.effortLabel");
	const pickUnconfirmed =
		nextTurn !== undefined && (nextTurn.modelWaiting || nextTurn.effortWaiting);
	return (
		<>
			{launch.hydrationError && (
				<LaunchFailureLine
					text={t("agents.runtime.launchSelectionUnavailable")}
				>
					<Button
						type="button"
						size="xs"
						variant="ghost"
						className="h-5 shrink-0"
						onClick={() => void run({ kind: "retry_hydration" })}
					>
						{t("common.retry")}
					</Button>
				</LaunchFailureLine>
			)}
			{launch.error && (
				<LaunchFailureLine
					text={launch.errorMessage ?? t("agents.runtime.pickFailed")}
					detail={launch.error}
				>
					<IconButton
						title={t("common.close")}
						showTooltip={false}
						className="size-5 shrink-0 text-destructive/70 hover:text-destructive"
						onClick={() => void run({ kind: "dismiss_error" })}
					>
						<X aria-hidden="true" />
					</IconButton>
				</LaunchFailureLine>
			)}
			<div
				className={cn(
					"flex min-w-0 items-center gap-0.5",
					// The state below is read whole: beside the pills where it
					// fits, else on the next line.
					pickUnconfirmed && "flex-wrap",
					className,
				)}
			>
				{launch.pending && pendingWords !== undefined && (
					<DropdownMenu>
						<DropdownMenuTrigger asChild>
							<IconButton
								title={pendingWords}
								className={
									launch.pending.error ? "text-destructive" : "text-amber-500"
								}
							>
								<Clock3 aria-hidden="true" />
							</IconButton>
						</DropdownMenuTrigger>
						<DropdownMenuContent className="w-max max-w-80">
							{/* A change that ended no longer applies: it says why instead. */}
							{launch.pending.error ? (
								<ErrorText className="px-2 py-1" title={launch.pending.error}>
									{pendingWords}
								</ErrorText>
							) : (
								<DropdownMenuLabel>{pendingWords}</DropdownMenuLabel>
							)}
							<p className="px-2 py-1 text-xs text-muted-foreground">
								{t("agents.runtime.discardSourceDescription")}
							</p>
							<DropdownMenuItem
								onSelect={() => {
									void run({ kind: "apply_pending" });
								}}
							>
								{t("agents.runtime.applySettingsNow")}
							</DropdownMenuItem>
							<DropdownMenuItem
								onSelect={() => {
									void run({ kind: "cancel_pending" });
								}}
							>
								{/* Nothing is pending once the change ended: the act
								    says what it leaves. */}
								{t(
									launch.pending.error
										? "agents.runtime.keepCurrentSettings"
										: "agents.runtime.cancelPendingSettings",
								)}
							</DropdownMenuItem>
						</DropdownMenuContent>
					</DropdownMenu>
				)}
				{(modelOptions.length > 0 ||
					launch.catalog.offered ||
					selection.model !== null ||
					observedModel !== null) &&
					pill(
						"launch-model",
						<AgentLaunchSelectionPicker
							icon={<Cpu aria-hidden="true" className="size-3.5 shrink-0" />}
							reveal={0}
							label={t("agents.chat.modelLabel")}
							display={modelDisplay}
							checkedValue={selection.loaded ? selection.model : null}
							options={selectableModelOptions}
							open={modelMenuOpen}
							onOpenChange={(open) => {
								setModelMenuOpen(open);
								loadCatalogOnOpen(open);
							}}
							status={pendingWords ?? catalogStatus}
							effect={effectBeside(nextTurn?.modelWaiting)}
							warning={modelQuotaNote ?? pickRefused(nextTurn?.modelWaiting)}
							waiting={pickWaiting(nextTurn?.modelWaiting)}
							footer={
								(modelRuntimeNote !== undefined ||
									launch.catalog.allowCustomModel ||
									(launch.catalog.allowSignIn &&
										catalogProvider !== undefined)) && (
									<>
										{modelRuntimeNote !== undefined && (
											<ModelRuntimeFooter note={modelRuntimeNote} />
										)}
										{launch.catalog.allowCustomModel && (
											<CustomModelMenuFooter
												disabledReason={restartsAfterTurn}
											/>
										)}
										{launch.catalog.allowSignIn &&
											catalogProvider !== undefined && (
												<SignInMenuFooter
													providerLabel={catalogProviderLabel}
												/>
											)}
									</>
								)
							}
							disabled={busy}
							onSelect={(value) => {
								if (value === ENTER_MODEL_VALUE) {
									setCustomModelOpen(true);
									return;
								}
								if (value === SIGN_IN_VALUE) {
									openCatalogSignIn();
									return;
								}
								void run(
									value === CHECK_FOR_UPDATES_VALUE
										? { kind: "check_for_updates" }
										: { kind: "select", field: "model", value },
								);
							}}
						/>,
					)}
				{(effortOptions.length > 0 ||
					selection.effort !== null ||
					launch.catalog.offered) &&
					pill(
						"launch-effort",
						<AgentLaunchSelectionPicker
							icon={<Gauge aria-hidden="true" className="size-3.5 shrink-0" />}
							reveal={1}
							label={t("agents.chat.effortLabel")}
							display={effortDisplay}
							checkedValue={selection.loaded ? selection.effort : null}
							options={selectableEffortOptions}
							warning={pickRefused(nextTurn?.effortWaiting)}
							waiting={pickWaiting(nextTurn?.effortWaiting)}
							open={effortMenuOpen}
							onOpenChange={(open) => {
								setEffortMenuOpen(open);
								loadCatalogOnOpen(open);
							}}
							status={pendingWords ?? catalogStatus}
							effect={effectBeside(nextTurn?.effortWaiting)}
							disabled={busy}
							onSelect={(value) => {
								void run({ kind: "select", field: "effort", value });
							}}
						/>,
					)}
				{pill(
					"launch-permissions",
					<AgentLaunchSelectionPicker
						icon={<Shield aria-hidden="true" className="size-3.5 shrink-0" />}
						reveal={2}
						label={t("agents.chat.permissionLabel")}
						display={
							!selection.loaded
								? t("agents.chat.permissionLabel")
								: permissionModeLabel(selection.permissionMode)
						}
						tone={
							selection.loaded && selection.permissionMode === "skip_permissions"
								? "danger"
								: undefined
						}
						checkedValue={selection.loaded ? selection.permissionMode : null}
						options={permissionOptions}
						open={permissionMenuOpen}
						onOpenChange={setPermissionMenuOpen}
						status={pendingWords}
						effect={restarts}
						disabled={
							busy ||
							restartsAfterTurn !== undefined ||
							permissionOptions.length === 0
						}
						onSelect={(value) => {
							void run({ kind: "select", field: "permissionMode", value });
						}}
					/>,
				)}
				{pickUnconfirmed && (
					<span
						role="status"
						className={cn(
							"shrink-0 whitespace-nowrap pl-1 text-[0.85em]",
							pickNotTaken ? "text-status-warn" : "text-muted-foreground",
						)}
					>
						{midTurnWaiting ? (
							nextTurn.modelWaiting && nextTurn.effortWaiting ? (
								<>
									<span className={DETAIL_REVEAL[1]}>{pickNote}</span>
									<span
										className={cn(DETAIL_FOLDED[1], DETAIL_REVEAL[0])}
									>
										{t("agents.runtime.namedFromNextStep", {
											pick: effortDisplay,
										})}
									</span>
									<span className={DETAIL_FOLDED[0]}>
										{t("agents.runtime.namedFromNextStep", {
											pick: `${modelDisplay} · ${effortDisplay}`,
										})}
									</span>
								</>
							) : nextTurn.modelWaiting ? (
								<>
									<span className={DETAIL_REVEAL[0]}>{pickNote}</span>
									<span className={DETAIL_FOLDED[0]}>
										{t("agents.runtime.namedFromNextStep", {
											pick: modelDisplay,
										})}
									</span>
								</>
							) : (
								<>
									<span className={DETAIL_REVEAL[1]}>{pickNote}</span>
									<span className={DETAIL_FOLDED[1]}>
										{t("agents.runtime.namedFromNextStep", {
											pick: effortDisplay,
										})}
									</span>
								</>
							)
						) : (
							pickNote
						)}
					</span>
				)}
			</div>
			<CustomModelDialog
				open={customModelOpen}
				providerLabel={catalogProviderLabel}
				value={selection.loaded ? (selection.model ?? "") : ""}
				onOpenChange={setCustomModelOpen}
				onSave={(value) => {
					void run({ kind: "select", field: "model", value });
				}}
			/>
			{signInDialog.dialog}
		</>
	);
}
