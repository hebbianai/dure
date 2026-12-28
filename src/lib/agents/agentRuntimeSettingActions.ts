import { isProviderModelSelection } from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import {
	definePaneAction,
	type PaneActionExecution,
} from "@/lib/workspace/pane/paneAction";
import { t } from "@/lib/i18n";
import type { Provider } from "@/types";
import type {
	AgentRuntimeLaunchExpectation,
	AgentRuntimeLaunchSelectionView,
} from "./agentRuntimeLaunchSelection";
import { agentRuntimeLaunchRejected } from "./agentRuntimeLaunchSelection";
import {
	catalogEffortOptions,
	catalogModelMenu,
	type ObservedProviderCatalogV1,
	type ObservedProviderModelV1,
} from "./providerModels";
import { providerPermissionOptions } from "./providerPermissions";

/** The code of a setting action refused because its owner is `busy`: a
 * terminal pane changing its runtime, or a Chat composer sending or running a
 * turn. */
export const PANE_ACTION_BUSY = "pane_action_busy";

/** Menu options and external actions are composed from the same provider catalog.
 * A model edit derives its effort from the action-time source, not this view.
 * A model the launch's runtime can't run is shown with why, never offered.
 * While a turn runs, a runtime that takes a named model and effort from its
 * next turn takes them; a change that restarts it is offered after the turn. */
export function agentRuntimeSettingActions({
	provider,
	launch,
	models,
	runtimeVersion,
	observedModel,
	busy,
	turnRunning = false,
	takesTurnSettings = false,
	allowCustomModel = false,
	refreshCatalog,
}: {
	provider: Provider;
	launch: AgentRuntimeLaunchSelectionView;
	models: readonly ObservedProviderModelV1[];
	/** The program version that will run the launch, when it is pinned apart
	 * from the CLI that reported `models`. */
	runtimeVersion?: string;
	observedModel: string | null;
	/** Nothing can change now: the pane is already changing its runtime. */
	busy: boolean;
	/** A turn runs or is being sent. */
	turnRunning?: boolean;
	/** The running runtime takes a named model and effort from its next turn,
	 * without a restart (#2718). */
	takesTurnSettings?: boolean;
	/** An older installed program can't list models: allow entering a valid
	 * model ID instead of restricting to the catalog allowlist. */
	allowCustomModel?: boolean;
	refreshCatalog?: () => Promise<ObservedProviderCatalogV1 | undefined>;
}) {
	const { options: catalogModels, runtimeNote: modelRuntimeNote } =
		catalogModelMenu(provider, models, runtimeVersion);
	const permissionOptions = providerPermissionOptions(provider);
	const effortOptions = catalogEffortOptions(
		provider,
		models,
		(launch.pending
			? launch.pending.selection.model
			: launch.loaded
				? launch.model
				: null) ?? observedModel,
	);
	/** The effort a model keeps: one it does not offer goes back to Auto. */
	const keptEffort = (model: string | null, effort: string | null) =>
		catalogEffortOptions(provider, models, model).some(
			(option) => option.value === effort,
		)
			? effort
			: null;
	const takesNextTurn =
		takesTurnSettings && !launch.pending && !launch.restartWaiting;
	/** Whether a pick of these is taken from the next turn: each named, or
	 * as it is (the backend's rule; it decides). Anything else restarts. */
	const inPlace = (model: string | null, effort: string | null) =>
		takesNextTurn &&
		(model !== null || model === launch.model) &&
		(effort !== null || effort === launch.effort);
	// During a turn, Auto restarts the runtime and so waits; a model that
	// takes the effort back to Auto does too.
	const restartWaits = turnRunning && takesNextTurn;
	const restartsAfterTurn = restartWaits
		? t("agents.runtime.restartsAfterTurn")
		: undefined;
	// Where the others are taken from the next turn, a model whose pick
	// restarts the runtime says so, as one that takes the effort back to Auto.
	// The selected one is no pick, whatever its catalog now offers.
	const modelOptions = takesNextTurn
		? catalogModels.map((option) =>
				option.unavailableReason !== undefined ||
				option.value === launch.model ||
				inPlace(option.value, keptEffort(option.value, launch.effort))
					? option
					: restartsAfterTurn
						? { ...option, unavailableReason: restartsAfterTurn }
						: { ...option, restarts: true as const },
			)
		: catalogModels;
	const busyReason = {
		code: PANE_ACTION_BUSY,
		message: "The pane is already changing its runtime.",
		retryable: true,
	};
	const turnReason = {
		code: PANE_ACTION_BUSY,
		message: "A turn is running; this restarts the agent, so it waits for the turn to end.",
		retryable: true,
	};
	const unavailable =
		busy || (turnRunning && !takesNextTurn)
			? busyReason
			: turnRunning
				? turnReason
				: undefined;
	const turnSettingUnavailable =
		busy || (turnRunning && !takesNextTurn) ? busyReason : undefined;
	const setting = (
		field: "model" | "effort" | "permissionMode",
		description: string,
		values: readonly (string | null)[] | undefined,
		current: string | null,
		unavailableNow: typeof unavailable,
		run: (
			value: string | null,
			expected: AgentRuntimeLaunchExpectation,
		) => Promise<PaneActionExecution>,
		nullable = values?.includes(null) ?? false,
	) =>
		definePaneAction(
			{
				description,
				...(launch.error ? { error: launch.error } : {}),
				parameters: {
					value: {
						type: "string",
						required: true,
						nullable,
						...(values !== undefined ? { values } : {}),
					},
					expectedSourceRevision: {
						type: "integer",
						minimum: 1,
						description:
							"Selection revision observed before this request; refuses a concurrent change.",
					},
					expectedConversationId: {
						type: "string",
						description:
							"Conversation observed before this request; refuses a different conversation.",
					},
				},
				current: {
					...(launch.loaded ? { value: current } : {}),
					...(launch.pending
						? {
								pendingValue: launch.pending.selection[field],
								pendingRequestId: launch.pending.requestId,
							}
						: {}),
					...(launch.selectionRevision !== undefined
						? { selectionRevision: launch.selectionRevision }
						: {}),
					...(launch.conversationId !== undefined
						? { conversationId: launch.conversationId }
						: {}),
				},
				...(unavailableNow ? { unavailable: unavailableNow } : {}),
			},
			({ value, expectedSourceRevision, expectedConversationId }) =>
				run(value as string | null, {
					...(expectedSourceRevision !== undefined
						? { expectedSourceRevision: expectedSourceRevision as number }
						: {}),
					...(expectedConversationId !== undefined
						? { expectedConversationId: expectedConversationId as string }
						: {}),
				}),
		);
	// A pending change waits for a turn or the switch: only its request fences it.
	const pendingAction = (
		description: string,
		run: (() => Promise<PaneActionExecution>) | undefined,
	) =>
		definePaneAction(
			{
				description,
				parameters: { expectedRequestId: { type: "string" } },
				current: launch.pending ? { requestId: launch.pending.requestId } : {},
				unavailable:
					!launch.pending || !run
						? {
								code: "settings_pending_missing",
								message: "There is no pending settings change.",
								retryable: false,
							}
						: undefined,
			},
			async ({ expectedRequestId }) => {
				if (
					expectedRequestId !== undefined &&
					expectedRequestId !== launch.pending?.requestId
				) {
					return {
						outcome: "refused",
						error: {
							code: "settings_pending_changed",
							message: "The pending settings change has changed.",
							retryable: true,
						},
					};
				}
				if (!run) return { outcome: "unchanged" };
				try {
					return await run();
				} catch (error) {
					return agentRuntimeLaunchRejected(error);
				}
			},
		);
	const { applyPendingNow, cancelPending } = launch;
	const actions = {
		"settings.applyPending": pendingAction(
			"Interrupt the current turn and apply the pending settings to the same conversation.",
			applyPendingNow
				? async () => {
						await applyPendingNow();
						return {
							outcome: "applied",
							value: { settings: launch.pending?.selection },
						};
					}
				: undefined,
		),
		"settings.cancelPending": pendingAction(
			"Cancel the pending settings change.",
			cancelPending
				? async () => ({
						outcome: (await cancelPending()) ? "applied" : "unchanged",
					})
				: undefined,
		),
		"settings.catalog": definePaneAction(
			{
				description:
					"Load the provider choices used by this pane's menus, then read pane state for updated action parameters.",
				parameters: {},
			},
			async () => {
				const observed = refreshCatalog
					? (await refreshCatalog())?.models
					: models;
				return observed
					? { outcome: "applied", value: { models: observed } }
					: {
							outcome: "failed",
							error: {
								code: "provider_catalog_unavailable",
								message: "Provider choices could not be loaded.",
								retryable: true,
							},
						};
			},
		),
		"settings.model": setting(
			"model",
			"Select the model while preserving this conversation.",
			allowCustomModel
				? undefined
				: [
						...(restartWaits ? [] : [null]),
						...modelOptions.flatMap(({ value, unavailableReason }) =>
							unavailableReason === undefined ? [value] : [],
						),
					],
			launch.model,
			turnSettingUnavailable,
			async (model, expected) => {
				if (
					allowCustomModel &&
					model !== null &&
					!isProviderModelSelection(model)
				) {
					return {
						outcome: "refused",
						error: {
							code: "pane_action_arguments_invalid",
							message: "Invalid value for value.",
							retryable: false,
						},
					};
				}
				if (
					allowCustomModel &&
					restartWaits &&
					model !== launch.model &&
					!inPlace(model, keptEffort(model, launch.effort))
				) {
					return { outcome: "refused", error: turnReason };
				}
				return launch.switchSelection(
					(source) => ({
						model,
						effort: keptEffort(model, source.effort),
						permissionMode: source.permissionMode,
					}),
					expected,
					inPlace(model, keptEffort(model, launch.effort))
						? { inPlace: true }
						: undefined,
				);
			},
			!restartWaits,
		),
		"settings.effort": setting(
			"effort",
			"Select reasoning effort while preserving this conversation.",
			[
				...(restartWaits ? [] : [null]),
				...effortOptions.map(({ value }) => value),
			],
			launch.effort,
			turnSettingUnavailable,
			(effort, expected) =>
				launch.switchSelection(
					(source) => ({ ...source, effort }),
					expected,
					inPlace(launch.model, effort) ? { inPlace: true } : undefined,
				),
		),
		"settings.permission": setting(
			"permissionMode",
			"Select permission mode while preserving this conversation.",
			permissionOptions.map(({ value }) => value),
			launch.permissionMode,
			unavailable,
			(permissionMode, expected) =>
				launch.switchSelection(
					(source) => ({
						...source,
						permissionMode: permissionMode as typeof source.permissionMode,
					}),
					expected,
					{ permission: true },
				),
		),
	};
	return {
		actions,
		/** `restarts`: on a runtime that takes the others from its next turn,
		 * this one's pick restarts it. */
		modelOptions,
		modelRuntimeNote,
		effortOptions,
		permissionOptions,
		/** During a turn, why a change that restarts the runtime waits. */
		restartsAfterTurn,
	};
}
