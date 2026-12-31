import type { LaunchQuotaReading } from "./launchMenu";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import {
	type DureAgentRuntimeLaunchSelectionV1,
	type DureProviderPermissionModeV1,
	isProviderPermissionMode,
} from "@/lib/ipc/dureAgentRuntime";
import { t } from "@/lib/i18n";
import { isRecord, nonEmptyString } from "@/lib/payloadGuards";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";
import type { Provider } from "@/types";
import {
	type AgentRuntimeLaunchFailure,
	type AgentRuntimeLaunchSelectionView,
	permissionsBusyRefusal,
} from "./agentRuntimeLaunchSelection";
import {
	type agentRuntimeSettingActions,
	PANE_ACTION_BUSY,
} from "./agentRuntimeSettingActions";
import type { ObservedTurnSettings } from "./chat/observedRuntimeFacts";
import {
	type ObservedProviderModelV1,
	PROVIDER_CATALOG_FAILURE_REASONS,
	type ProviderCatalogFailureReason,
	sameObservedTurnEffort,
	sameObservedTurnModel,
} from "./providerModels";

/** One menu entry of a launch pill. With an `unavailableReason` it is shown
 * with that reason and can't be chosen. */
interface AgentLaunchSelectionOptionV1 {
	readonly value: string;
	readonly label: string;
	readonly tone?: "danger";
	readonly unavailableReason?: string;
	/** In a menu whose picks the runtime takes from its next turn, this pick
	 * restarts it instead (#2718). A window that predates it reads none. */
	readonly restarts?: true;
}

/** Everything the launch pills (model, effort, permissions) present, computed
 * once by the surface that owns the Agent's launch selection. It is plain
 * JSON: an Agent's large window renders the copy its source pane sends, so
 * both surfaces show the same selection, menus and failures (#624). */
export interface AgentLaunchSelectionPresentationV1 {
	readonly loaded: boolean;
	readonly hydrationError: boolean;
	readonly model: string | null;
	readonly effort: string | null;
	readonly permissionMode: DureProviderPermissionModeV1;
	readonly switching: boolean;
	/** The owner takes no pick now: a terminal pane while it resumes the
	 * Agent, switches how it runs or holds an account switch for the turn's
	 * end; a Chat composer while it sends or runs a turn. Its own pills are
	 * locked then, and so are those that follow them elsewhere. A window that
	 * predates it ignores it. */
	readonly busy?: true;
	/** Failure detail, shown as the error's title. */
	readonly error: string | null;
	readonly errorMessage?: string;
	readonly pending?: {
		readonly requestId: string;
		readonly selection: DureAgentRuntimeLaunchSelectionV1;
		readonly error?: string;
	};
	readonly observedModel: string | null;
	/** The provider catalog behind the model and effort menus. `offered`: it
	 * loads on demand when a menu opens. */
	readonly catalog: {
		readonly offered: boolean;
		readonly status: "idle" | "loading" | "failed";
		/** Provider behind the catalog, so notices and dialogs name it. A
		 * window that predates it ignores it. */
		readonly provider?: Provider;
		/** Why `status` is `"failed"`, when the backend named a specific
		 * refusal. A window that predates it ignores it. */
		readonly failure?: ProviderCatalogFailureReason;
		/** Whether the model menu offers entering a model name (an older
		 * installed program that can't list models). A window that predates it
		 * ignores it. */
		readonly allowCustomModel?: true;
		/** Whether the model menu offers opening sign-in for a missing login. A
		 * window that predates it ignores it. */
		readonly allowSignIn?: true;
		/** Local account profile to sign in when `allowSignIn` is set, if not
		 * the provider's default login. */
		readonly signInAccountId?: string;
	};
	readonly modelOptions: readonly AgentLaunchSelectionOptionV1[];
	/** The model menu's footer when a model needs a newer runtime: what this
	 * Chat runs, offered with an update check. */
	readonly modelRuntimeNote?: string;
	/** The model's quota on the Agent's account is used up, and until when
	 * (`work is at its Gemini Models limit · resets in 2h 10m`, #1925). A
	 * window that predates it ignores it. */
	readonly modelQuotaNote?: string;
	readonly modelQuotas?: readonly LaunchQuotaReading[];
	readonly effortOptions: readonly AgentLaunchSelectionOptionV1[];
	readonly permissionOptions: readonly AgentLaunchSelectionOptionV1[];
	/** The running runtime takes a named model and effort without a restart
	 * (#2718): which pick it has not said it runs, whether that pick waits for
	 * the next turn or next step, runs from the turn that runs now, or did not
	 * take, and whether a pick made now applies from the next step inside the
	 * running turn (`appliesMidTurn`). A window that predates it reads none. */
	readonly nextTurn?: {
		readonly modelWaiting: boolean;
		readonly effortWaiting: boolean;
		readonly state: NextTurnPickState;
		readonly appliesMidTurn?: true;
	};
	/** A turn runs on such a runtime: why Auto and a permission mode, which
	 * restart it, wait for the turn to end. */
	readonly restartsAfterTurn?: string;
	/** The pane records the conversation a restart resumes, so a pick that
	 * restarts the agent keeps it (#2718). Without it the menus say only that
	 * the agent restarts. A window that predates it ignores it. */
	readonly keepsConversation?: true;
}

/** Where a pick the runtime has not said it runs stands (#2718). Kept to the
 * original three values so older windows' `parseNextTurn` still accepts the
 * whole presentation; `appliesMidTurn` refines `next_turn` to the next step. */
type NextTurnPickState = "next_turn" | "this_turn" | "not_taken";
const NEXT_TURN_PICK_STATES: readonly NextTurnPickState[] = [
	"next_turn",
	"this_turn",
	"not_taken",
];

/** Which pick a runtime that takes a named model and effort without a restart
 * has not said it runs (#2718), and where it stands: it runs from the turn
 * that runs now when that turn started with it, and did not take when that
 * turn's end says the runtime ran other values; else it waits (`next_turn`,
 * with `appliesMidTurn: true` during a running turn on an in-session runtime).
 * None for any other runtime. */
export function nextTurnPresentation(
	launch: Pick<
		AgentRuntimeLaunchSelectionView,
		"loaded" | "model" | "effort" | "pending" | "restartWaiting"
	>,
	observed: ObservedTurnSettings | null,
	options?: {
		readonly provider?: Provider;
		readonly models?: readonly ObservedProviderModelV1[];
		readonly turnRunning?: boolean;
	},
): AgentLaunchSelectionPresentationV1["nextTurn"] {
	if (!observed || launch.pending || launch.restartWaiting) return undefined;
	const provider = options?.provider ?? "codex";
	const models = options?.models;
	const modelWaiting =
		launch.loaded &&
		launch.model !== null &&
		!sameObservedTurnModel(provider, launch.model, observed.model, models);
	const effortWaiting =
		launch.loaded &&
		launch.effort !== null &&
		!sameObservedTurnEffort(provider, launch.effort, observed.effort);
	const started = observed.started;
	const carried =
		started !== undefined &&
		(!modelWaiting ||
			sameObservedTurnModel(provider, launch.model, started.model, models)) &&
		(!effortWaiting ||
			sameObservedTurnEffort(provider, launch.effort, started.effort));
	const appliesMidTurn =
		observed.inSession === true && options?.turnRunning === true;
	return {
		modelWaiting,
		effortWaiting,
		state: !carried
			? "next_turn"
			: started.ended
				? "not_taken"
				: "this_turn",
		...(appliesMidTurn ? { appliesMidTurn: true as const } : {}),
	};
}

const SELECTION_FIELDS = ["model", "effort", "permissionMode"] as const;
type AgentLaunchSelectionField = (typeof SELECTION_FIELDS)[number];
const PLAIN_COMMANDS = [
	"apply_pending",
	"cancel_pending",
	"check_for_updates",
	"load_catalog",
	"retry_hydration",
	"dismiss_error",
] as const;

/** What a launch pill asks for. Plain data, so a surface that does not own
 * the launch selection can send it to the one that does. */
export type AgentLaunchSelectionCommand =
	| {
			readonly kind: "select";
			readonly field: AgentLaunchSelectionField;
			readonly value: string | null;
	  }
	| { readonly kind: (typeof PLAIN_COMMANDS)[number] };

/** A launch-pill surface: what it presents and where its commands run. */
export interface AgentLaunchSelectionSurface {
	readonly presentation: AgentLaunchSelectionPresentationV1;
	/** Settles once the command ran; a failure shows in the presentation. */
	run(command: AgentLaunchSelectionCommand): Promise<void>;
}

type AgentRuntimeSettings = ReturnType<typeof agentRuntimeSettingActions>;

/** The model the Agent runs: the one picked for it, else the one its session
 * reported for the provider's default; null while neither is known. */
export function presentedModel(
	launch: Pick<AgentLaunchSelectionPresentationV1, "loaded" | "model" | "observedModel"> | undefined,
): string | null {
	return (launch?.loaded ? launch.model : null) ?? launch?.observedModel ?? null;
}

/** The presentation of the launch selection this surface owns. */
export function agentLaunchSelectionPresentation({
	launch,
	settings,
	observedModel,
	catalog,
	modelQuotaNote,
	modelQuotas,
	nextTurn,
	busy = false,
}: {
	launch: AgentRuntimeLaunchSelectionView;
	settings: AgentRuntimeSettings;
	observedModel: string | null;
	catalog: AgentLaunchSelectionPresentationV1["catalog"];
	modelQuotaNote?: string;
	modelQuotas?: readonly LaunchQuotaReading[];
	nextTurn?: AgentLaunchSelectionPresentationV1["nextTurn"];
	/** Whether the owner refuses picks now, as its setting actions do. */
	busy?: boolean;
}): AgentLaunchSelectionPresentationV1 {
	const option = ({
		value,
		label,
		tone,
		unavailableReason,
		restarts,
	}: AgentLaunchSelectionOptionV1): AgentLaunchSelectionOptionV1 => ({
		value,
		label,
		...(tone ? { tone } : {}),
		...(unavailableReason !== undefined ? { unavailableReason } : {}),
		...(restarts ? { restarts } : {}),
	});
	return {
		loaded: launch.loaded,
		hydrationError: launch.hydrationError,
		model: launch.model,
		effort: launch.effort,
		permissionMode: launch.permissionMode,
		switching: launch.switching,
		...(busy ? { busy: true } : {}),
		error: launch.error,
		...(launch.errorMessage !== undefined
			? { errorMessage: launch.errorMessage }
			: {}),
		...(launch.pending
			? {
					pending: {
						requestId: launch.pending.requestId,
						selection: {
							model: launch.pending.selection.model,
							effort: launch.pending.selection.effort,
							permissionMode: launch.pending.selection.permissionMode,
						},
						...(launch.pending.error !== undefined
							? { error: launch.pending.error }
							: {}),
					},
				}
			: {}),
		observedModel,
		catalog,
		modelOptions: settings.modelOptions.map(option),
		...(settings.modelRuntimeNote !== undefined
			? { modelRuntimeNote: settings.modelRuntimeNote }
			: {}),
		...(modelQuotaNote !== undefined ? { modelQuotaNote } : {}),
		...(modelQuotas ? { modelQuotas } : {}),
		effortOptions: settings.effortOptions.map(option),
		permissionOptions: settings.permissionOptions.map(option),
		...(nextTurn ? { nextTurn } : {}),
		...(settings.restartsAfterTurn !== undefined
			? { restartsAfterTurn: settings.restartsAfterTurn }
			: {}),
		...(launch.conversationId !== undefined ? { keepsConversation: true } : {}),
	};
}

/** What a pick the owner refused for being busy says: nothing changed, and
 * why. A permission pick says so in its own words, the ones its backend's
 * refusal has. A switch that fails says so through the launch selection
 * itself. */
function busyRefusal(
	execution: PaneActionExecution,
	permission = false,
): AgentRuntimeLaunchFailure | undefined {
	if (
		execution.outcome !== "refused" ||
		execution.error.code !== PANE_ACTION_BUSY
	) {
		return undefined;
	}
	return permission
		? permissionsBusyRefusal()
		: {
				detail: t("agents.runtime.busyRefusedDetail"),
				message: t("agents.runtime.busyRefused"),
			};
}

/** Runs a launch-pill command where the launch selection is owned: through
 * the same `settings.*` handlers the pane publishes for `dure client pane
 * act`, so their availability and revision checks apply to every caller.
 * Settles with what to show when the owner refused it for being busy. */
export function agentLaunchSelectionCommandRunner(
	{ actions }: AgentRuntimeSettings,
	launch: Pick<
		AgentRuntimeLaunchSelectionView,
		"retryHydration" | "dismissError"
	>,
): (
	command: AgentLaunchSelectionCommand,
) => Promise<AgentRuntimeLaunchFailure | undefined> {
	return async (command) => {
		switch (command.kind) {
			case "select": {
				const action =
					command.field === "model"
						? actions["settings.model"]
						: command.field === "effort"
							? actions["settings.effort"]
							: actions["settings.permission"];
				return busyRefusal(
					await action({ value: command.value }),
					command.field === "permissionMode",
				);
			}
			case "apply_pending":
				return busyRefusal(await actions["settings.applyPending"]());
			case "cancel_pending":
				return busyRefusal(await actions["settings.cancelPending"]());
			case "load_catalog":
				await actions["settings.catalog"]();
				return;
			case "check_for_updates":
				checkForAppUpdatesInSettings();
				return;
			case "retry_hydration":
				launch.retryHydration();
				return;
			case "dismiss_error":
				launch.dismissError();
				return;
		}
	};
}

const MAX_TEXT = 4_096;
const MAX_OPTIONS = 256;

function text(value: unknown): value is string {
	return typeof value === "string" && value.length <= MAX_TEXT;
}

function parseModelQuotas(value: unknown): LaunchQuotaReading[] | null {
	if (!Array.isArray(value) || value.length > MAX_OPTIONS) return null;
	const groups: LaunchQuotaReading[] = [];
	for (const row of value) {
		if (!isRecord(row) || !text(row.quotaGroup) || !row.quotaGroup || !isRecord(row.usage) ||
			(row.label !== undefined && !text(row.label)) || groups.some((group) => group.quotaGroup === row.quotaGroup)) return null;
		const { accountName, leftPercent, fullUntilMs } = row.usage;
		if (!text(accountName) || (leftPercent !== undefined &&
			(typeof leftPercent !== "number" || !Number.isFinite(leftPercent) || leftPercent < 0 || leftPercent > 100)) ||
			(fullUntilMs !== undefined && (typeof fullUntilMs !== "number" || !Number.isSafeInteger(fullUntilMs) ||
				fullUntilMs <= 0 || fullUntilMs > 8.64e15))) return null;
		groups.push({ quotaGroup: row.quotaGroup, label: row.label, usage: { accountName, leftPercent, fullUntilMs } });
	}
	return groups;
}

function nullableText(value: unknown): value is string | null {
	return value === null || text(value);
}

function parseOptions(
	value: unknown,
): AgentLaunchSelectionOptionV1[] | undefined {
	if (!Array.isArray(value) || value.length > MAX_OPTIONS) return undefined;
	const options: AgentLaunchSelectionOptionV1[] = [];
	for (const candidate of value) {
		if (
			!isRecord(candidate) ||
			!nonEmptyString(candidate.value) ||
			!text(candidate.value) ||
			!text(candidate.label) ||
			(candidate.tone !== undefined && candidate.tone !== "danger") ||
			(candidate.unavailableReason !== undefined &&
				!text(candidate.unavailableReason)) ||
			(candidate.restarts !== undefined && candidate.restarts !== true)
		)
			return undefined;
		options.push({
			value: candidate.value,
			label: candidate.label,
			...(candidate.tone ? { tone: candidate.tone } : {}),
			...(candidate.unavailableReason !== undefined
				? { unavailableReason: candidate.unavailableReason }
				: {}),
			...(candidate.restarts ? { restarts: true } : {}),
		});
	}
	return options;
}

function parsePending(
	value: unknown,
): AgentLaunchSelectionPresentationV1["pending"] | undefined {
	if (!isRecord(value) || !isRecord(value.selection)) return undefined;
	const { selection } = value;
	if (
		!nonEmptyString(value.requestId) ||
		!text(value.requestId) ||
		(value.error !== undefined && !text(value.error)) ||
		!nullableText(selection.model) ||
		!nullableText(selection.effort) ||
		!isProviderPermissionMode(selection.permissionMode)
	)
		return undefined;
	return {
		requestId: value.requestId,
		selection: {
			model: selection.model,
			effort: selection.effort,
			permissionMode: selection.permissionMode,
		},
		...(value.error !== undefined ? { error: value.error } : {}),
	};
}

/** A presentation another window sent, or undefined when it is malformed. */
export function parseAgentLaunchSelectionPresentation(
	value: unknown,
): AgentLaunchSelectionPresentationV1 | undefined {
	if (!isRecord(value) || !isRecord(value.catalog)) return undefined;
	const { catalog } = value;
	const pending =
		value.pending === undefined ? undefined : parsePending(value.pending);
	const modelOptions = parseOptions(value.modelOptions);
	const modelQuotas = value.modelQuotas === undefined ? undefined : parseModelQuotas(value.modelQuotas);
	const modelRuntimeNote =
		value.modelRuntimeNote === undefined
			? undefined
			: text(value.modelRuntimeNote)
				? value.modelRuntimeNote
				: null;
	const modelQuotaNote =
		value.modelQuotaNote === undefined
			? undefined
			: text(value.modelQuotaNote)
				? value.modelQuotaNote
				: null;
	const effortOptions = parseOptions(value.effortOptions);
	const permissionOptions = parseOptions(value.permissionOptions);
	const nextTurn =
		value.nextTurn === undefined ? undefined : parseNextTurn(value.nextTurn);
	if (
		typeof value.loaded !== "boolean" ||
		typeof value.hydrationError !== "boolean" ||
		typeof value.switching !== "boolean" ||
		(value.busy !== undefined && typeof value.busy !== "boolean") ||
		!nullableText(value.model) ||
		!nullableText(value.effort) ||
		!isProviderPermissionMode(value.permissionMode) ||
		!nullableText(value.error) ||
		(value.errorMessage !== undefined && !text(value.errorMessage)) ||
		(value.pending !== undefined && !pending) ||
		!nullableText(value.observedModel) ||
		typeof catalog.offered !== "boolean" ||
		(catalog.status !== "idle" &&
			catalog.status !== "loading" &&
			catalog.status !== "failed") ||
		(catalog.provider !== undefined &&
			!PROVIDER_IDS.includes(catalog.provider as Provider)) ||
		(catalog.failure !== undefined &&
			!PROVIDER_CATALOG_FAILURE_REASONS.includes(
				catalog.failure as ProviderCatalogFailureReason,
			)) ||
		(catalog.allowCustomModel !== undefined &&
			catalog.allowCustomModel !== true) ||
		(catalog.allowSignIn !== undefined && catalog.allowSignIn !== true) ||
		(catalog.signInAccountId !== undefined &&
			(!nonEmptyString(catalog.signInAccountId) ||
				!text(catalog.signInAccountId))) ||
		!modelOptions ||
		modelRuntimeNote === null ||
		modelQuotaNote === null || modelQuotas === null ||
		!effortOptions ||
		!permissionOptions ||
		nextTurn === null ||
		(value.restartsAfterTurn !== undefined && !text(value.restartsAfterTurn)) ||
		(value.keepsConversation !== undefined && value.keepsConversation !== true)
	)
		return undefined;
	return {
		loaded: value.loaded,
		hydrationError: value.hydrationError,
		model: value.model,
		effort: value.effort,
		permissionMode: value.permissionMode,
		switching: value.switching,
		...(value.busy === true ? { busy: true } : {}),
		error: value.error,
		...(value.errorMessage !== undefined
			? { errorMessage: value.errorMessage }
			: {}),
		...(pending ? { pending } : {}),
		observedModel: value.observedModel,
		catalog: {
			offered: catalog.offered,
			status: catalog.status,
			...(catalog.provider !== undefined
				? { provider: catalog.provider as Provider }
				: {}),
			...(catalog.failure !== undefined
				? { failure: catalog.failure as ProviderCatalogFailureReason }
				: {}),
			...(catalog.allowCustomModel === true
				? { allowCustomModel: true as const }
				: {}),
			...(catalog.allowSignIn === true ? { allowSignIn: true as const } : {}),
			...(typeof catalog.signInAccountId === "string"
				? { signInAccountId: catalog.signInAccountId }
				: {}),
		},
		modelOptions,
		...(modelRuntimeNote !== undefined ? { modelRuntimeNote } : {}),
		...(modelQuotaNote !== undefined ? { modelQuotaNote } : {}),
		...(modelQuotas ? { modelQuotas } : {}),
		effortOptions,
		permissionOptions,
		...(nextTurn ? { nextTurn } : {}),
		...(value.restartsAfterTurn !== undefined
			? { restartsAfterTurn: value.restartsAfterTurn }
			: {}),
		...(value.keepsConversation === true ? { keepsConversation: true } : {}),
	};
}

function parseNextTurn(
	value: unknown,
): AgentLaunchSelectionPresentationV1["nextTurn"] | null {
	if (
		!isRecord(value) ||
		typeof value.modelWaiting !== "boolean" ||
		typeof value.effortWaiting !== "boolean" ||
		!NEXT_TURN_PICK_STATES.includes(value.state as NextTurnPickState) ||
		(value.appliesMidTurn !== undefined && value.appliesMidTurn !== true)
	)
		return null;
	return {
		modelWaiting: value.modelWaiting,
		effortWaiting: value.effortWaiting,
		state: value.state as NextTurnPickState,
		...(value.appliesMidTurn === true ? { appliesMidTurn: true as const } : {}),
	};
}

/** A command another window sent, or undefined when it is malformed. */
export function parseAgentLaunchSelectionCommand(
	value: unknown,
): AgentLaunchSelectionCommand | undefined {
	if (!isRecord(value)) return undefined;
	if (value.kind === "select") {
		return SELECTION_FIELDS.includes(
			value.field as AgentLaunchSelectionField,
		) && nullableText(value.value)
			? {
					kind: "select",
					field: value.field as AgentLaunchSelectionField,
					value: value.value,
				}
			: undefined;
	}
	const kind = PLAIN_COMMANDS.find((candidate) => candidate === value.kind);
	return kind ? { kind } : undefined;
}
