// Pure About-tab model and backend runtime actions for the Work right side (#2651).
// Model/Effort edits go straight through the backend runtime selection change
// (`transitionAgentRuntime` + `agentProviderCatalogSource`) so About never
// depends on an open pane in Spaces.
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { agentRuntimeLaunchFailure } from "@/lib/agents/agentRuntimeLaunchSelection";
import { transitionAgentRuntime } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	catalogEffortOptions,
	catalogModelMenu,
	humanizeModelId,
	type ObservedProviderCatalogV1,
} from "@/lib/agents/providerModels";
import { t } from "@/lib/i18n";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeLaunchSelectionV1,
} from "@/lib/ipc/dureAgentRuntime";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { WorkClaimV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import type { Agent, Provider } from "@/types";

interface AboutLaunchOption {
	readonly value: string | null;
	readonly label: string;
	readonly unavailableReason?: string;
}

export interface AboutLaunchField {
	readonly display: string;
	readonly editable: boolean;
	readonly checkedValue: string | null;
	readonly options: readonly AboutLaunchOption[];
	readonly busy: boolean;
	readonly status?: string;
	readonly footerNote?: string;
}

export interface AboutLaunchFacts {
	readonly model?: AboutLaunchField;
	readonly effort?: AboutLaunchField;
}

/** One-line task summary shown at the top of About: the claimed issue's title
 * when GitHub answered, else the claim's note. Absent when neither is known. */
export function resolveAboutSummary({
	claim,
	issue,
}: {
	claim?: WorkClaimV1;
	issue?: GitHubIssueSummary | null;
}): string | undefined {
	const issueTitle = issue?.title?.trim();
	if (issueTitle) return issueTitle;
	const note = claim?.note?.trim();
	if (note) return note;
	return undefined;
}

/** Formats a stored effort token (`high`, `medium`) as plain text when no
 * provider option list is available to give its label. */
function humanizeEffort(effort: string): string {
	const trimmed = effort.trim();
	if (!trimmed) return trimmed;
	return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
}

/** Resolves the Model and Effort rows for the About tab from the backend's
 * committed launch selection and on-demand provider catalog, with no dependency
 * on an open pane. Any unknown fact is omitted. */
export function resolveAboutLaunchFacts({
	provider,
	selection,
	catalog,
	catalogLoading = false,
	catalogError = false,
	editable,
	busy = false,
}: {
	provider: Provider;
	selection?: Pick<DureAgentRuntimeLaunchSelectionV1, "model" | "effort">;
	catalog?: ObservedProviderCatalogV1;
	catalogLoading?: boolean;
	catalogError?: boolean;
	editable: boolean;
	busy?: boolean;
}): AboutLaunchFacts {
	const models = catalog?.models ?? [];
	const modelMenu = catalogModelMenu(
		provider,
		models,
		catalog?.chatRuntimeVersion,
	);
	const selectedModelValue = selection?.model ?? null;
	const effortOptions = catalogEffortOptions(
		provider,
		models,
		selectedModelValue,
	);
	const catalogStatus = catalogLoading
		? t("agents.runtime.modelsLoading")
		: catalogError
			? t("agents.runtime.modelsLoadFailed")
			: undefined;

	const selectedModelOption = modelMenu.options.find(
		(option) => option.value === selectedModelValue,
	);
	const hasModel = editable || selectedModelValue !== null;
	const model: AboutLaunchField | undefined = hasModel
		? {
				display:
					selectedModelOption?.label ??
					(selectedModelValue !== null
						? humanizeModelId(selectedModelValue)
						: t("agents.quickDispatch.autoModel")),
				editable,
				checkedValue: selectedModelValue,
				options: [
					{ value: null, label: t("agents.quickDispatch.autoModel") },
					...modelMenu.options,
				],
				busy,
				...(catalogStatus ? { status: catalogStatus } : {}),
				...(modelMenu.runtimeNote ? { footerNote: modelMenu.runtimeNote } : {}),
			}
		: undefined;

	const selectedEffortValue = selection?.effort ?? null;
	const selectedEffortOption = effortOptions.find(
		(option) => option.value === selectedEffortValue,
	);
	// Offer Effort when editable and either an effort is set, the catalog hasn't
	// ruled it out yet, or the loaded catalog supports effort for this model.
	const catalogRulesOutEffort =
		catalog !== undefined && effortOptions.length === 0;
	const hasEffort =
		selectedEffortValue !== null || (editable && !catalogRulesOutEffort);
	const effort: AboutLaunchField | undefined = hasEffort
		? {
				display:
					selectedEffortOption?.label ??
					(selectedEffortValue !== null
						? humanizeEffort(selectedEffortValue)
						: t("agents.quickDispatch.autoEffort")),
				editable: editable && !catalogRulesOutEffort,
				checkedValue: selectedEffortValue,
				options: [
					{ value: null, label: t("agents.quickDispatch.autoEffort") },
					...effortOptions,
				],
				busy,
				...(catalogStatus ? { status: catalogStatus } : {}),
			}
		: undefined;

	return {
		...(model ? { model } : {}),
		...(effort ? { effort } : {}),
	};
}

/** Reads an agent's committed launch selection directly from its owning
 * backend without requiring an open pane. */
export async function inspectAgentLaunchSelection(
	agentId: string,
	profileId: string,
	createClient: typeof createDureAgentRuntimeClient = createDureAgentRuntimeClient,
): Promise<DureAgentRuntimeLaunchSelectionV1 | undefined> {
	const inspected = await createClient({ profileId }).inspect(agentId);
	if (inspected.state === "stable") return inspected.launchSelection;
	if (inspected.state === "closed") return inspected.source?.launchSelection;
	if (inspected.state === "repair_required") {
		return inspected.sourceLaunchSelection;
	}
	return undefined;
}

/** Updates an agent's model or effort through the shared backend runtime
 * selection change (`transitionAgentRuntime`), independent of any open pane. */
export async function updateAgentLaunchSelection(
	agentId: string,
	field: "model" | "effort",
	value: string | null,
	transition: typeof transitionAgentRuntime = transitionAgentRuntime,
): Promise<{ readonly error?: string; readonly errorTitle?: string }> {
	try {
		await transition({
			agentId,
			targetLaunchSelectionUpdate: (source) => ({
				...source,
				[field]: value,
			}),
		});
		return {};
	} catch (error) {
		const failure = agentRuntimeLaunchFailure(error);
		return { error: failure.message, errorTitle: failure.detail };
	}
}

/** Stops an agent's session while keeping the agent, its conversation, and its
 * folder — the exact `agent_runtime.stop` operation `dure stop --keep` uses. */
export async function stopAndKeepAgent(
	agent: Agent,
	createClient: typeof createDureAgentRuntimeClient = createDureAgentRuntimeClient,
): Promise<{ readonly alreadyStopped: boolean }> {
	const profileId = agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
	const client = createClient({ profileId });
	const inspected = await client.inspect(agent.id);
	if (inspected.state === "closed") {
		return { alreadyStopped: true };
	}
	await client.stop(agent.id, inspected.routeAuthority);
	return { alreadyStopped: false };
}
