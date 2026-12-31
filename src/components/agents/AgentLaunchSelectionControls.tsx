import { Clock3, X } from "lucide-react";
import type { ReactElement, ReactNode } from "react";
import { AgentLaunchMenu, type AgentLaunchMenuProps } from "@/components/agents/AgentLaunchMenu";
import { LaunchEffortOptions, LaunchModelList, LaunchPermissionOptions } from "@/components/agents/LaunchMenuOptions";
import type { AgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { splitQuotaGroups } from "@/lib/agents/launchMenu";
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
} from "@/components/ui/dropdown-menu";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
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

function PickNotes({ effect, status, warning, waiting }: {
	effect?: string;
	status?: string;
	warning?: string;
	waiting?: string;
}) {
	return (
		<div className="space-y-1 px-2 py-1 text-xs text-muted-foreground">
			{warning && <p role="note" className="text-status-warn">{warning}</p>}
			{waiting && <p role="status">{waiting}</p>}
			{status && <p role="status">{status}</p>}
			{effect && <p>{effect}</p>}
		</div>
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
	const { note: modelQuotaNote, readings: modelQuotas } = useModelQuotaNote(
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
			modelQuotas,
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
	const signInDialog = useSignInDialog();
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
	const auto = (current: string | null) => ({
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
	const selectableModelOptions = modelOptions.map((option) =>
			option.restarts && selectedEffortLabel !== null
				? {
						...option,
						restartsBecause: t("agents.runtime.optionRestartsEffort", {
							effort: selectedEffortLabel,
						}),
					}
				: option,
	);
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
	function select(field: "model" | "effort" | "permissionMode", value: string | null) {
		if (selection.loaded && selection[field] === value) return;
		void run({ kind: "select", field, value });
	}
	const rows: AgentLaunchMenuProps["rows"] = {};
	const providerId = catalogProvider ?? "";
	const catalogIssue = launch.catalog.allowCustomModel
		? { failure: "version_unsupported" as const, allowCustomModel: true }
		: launch.catalog.allowSignIn && catalogProvider
			? { failure: "not_signed_in" as const, onSignIn: openCatalogSignIn }
			: undefined;
	const slot = (id: Parameters<AgentLaunchControlsPresentation["slot"]>[0]) =>
		presentation && ((node: ReactElement) => presentation.slot(id, node));
	if (!presentation?.hidden.has("launch-model") &&
		(modelOptions.length || launch.catalog.offered || selection.model !== null || observedModel !== null)) {
		const group = { providerId, label: catalogProviderLabel, models: selectableModelOptions, catalogIssue };
		const groups = launch.modelQuotas && !catalogIssue ? splitQuotaGroups(group, launch.modelQuotas) : [group];
		const warning = modelQuotaNote ?? pickRefused(nextTurn?.modelWaiting);
		const waiting = pickWaiting(nextTurn?.modelWaiting);
		rows.model = {
			value: modelDisplay, warning: !!warning, note: warning ?? waiting,
			slot: slot("launch-model"),
			content: (
				<>
					<PickNotes effect={effectBeside(nextTurn?.modelWaiting)} warning={warning} waiting={waiting}
						status={pendingWords ?? (catalogIssue ? undefined : catalogStatus)} />
					<LaunchModelList
						groups={groups}
						selected={selection.loaded && selection.model ? { providerId, model: selection.model } : null}
						auto={{ ...auto(selection.model), hint: "", onSelect: () => select("model", null) }}
						canUseTypedModel={() => !restartsAfterTurn}
						onSelect={(_, value) => select("model", value)}
					/>
					{modelRuntimeNote && (
						<>
							<DropdownMenuLabel>{modelRuntimeNote}</DropdownMenuLabel>
							<DropdownMenuItem onSelect={() => void run({ kind: "check_for_updates" })}>
								{t("settings.general.appUpdates.check")}
							</DropdownMenuItem>
						</>
					)}
				</>
			),
		};
	}
	if (!presentation?.hidden.has("launch-effort") &&
		(effortOptions.length || selection.effort !== null || launch.catalog.offered)) {
		const warning = pickRefused(nextTurn?.effortWaiting);
		const waiting = pickWaiting(nextTurn?.effortWaiting);
		rows.effort = {
			value: effortDisplay, warning: !!warning, note: warning ?? waiting,
			slot: slot("launch-effort"),
			content: (
				<>
					<PickNotes effect={effectBeside(nextTurn?.effortWaiting)} warning={warning} waiting={waiting}
						status={pendingWords ?? catalogStatus} />
					<LaunchEffortOptions options={effortOptions} value={selection.loaded ? selection.effort : null}
						auto={auto(selection.effort)} onSelect={(value) => select("effort", value)} />
				</>
			),
		};
	}
	if (!presentation?.hidden.has("launch-permissions")) {
		const value = selection.loaded ? permissionModeLabel(selection.permissionMode) : t("agents.chat.permissionLabel");
		rows.permissions = {
			value, danger: selection.loaded && selection.permissionMode === "skip_permissions",
			beside: selection.loaded && selection.permissionMode === "skip_permissions" ? value : undefined,
			slot: slot("launch-permissions"),
			disabled: restartsAfterTurn !== undefined || permissionOptions.length === 0,
			content: (
				<>
					<PickNotes status={pendingWords} effect={restarts} />
					<LaunchPermissionOptions options={permissionOptions} value={selection.loaded ? selection.permissionMode : null}
						onSelect={(value) => select("permissionMode", value)} />
				</>
			),
		};
	}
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
				{Object.keys(rows).length > 0 && (
					<AgentLaunchMenu
						surface="running"
						model={rows.model?.value ?? rows.effort?.value ?? rows.permissions?.value ?? ""}
						effort={selection.loaded && rows.model && rows.effort && selection.effort ? effortDisplay : undefined}
						rows={rows}
						disabled={busy}
						modelPickerRequest={modelPickerRequest}
						onFieldOpen={(field) => {
							if (field === "model" || field === "effort") void run({ kind: "load_catalog" });
						}}
					/>
				)}
				{pickUnconfirmed && (
					<span role="status" className={cn("pl-1 text-[0.85em]", pickNotTaken ? "text-status-warn" : "text-muted-foreground")}>
						{pickNote}
					</span>
				)}
			</div>
			{signInDialog.dialog}
		</>
	);
}
