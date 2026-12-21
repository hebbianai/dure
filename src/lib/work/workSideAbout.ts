// Pure About-tab model and stop-and-keep command for the Work right side (#2651).
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import { humanizeModelId } from "@/lib/agents/providerModels";
import { t } from "@/lib/i18n";
import {
	createDureAgentRuntimeClient,
	type DureAgentRuntimeLaunchSelectionV1,
} from "@/lib/ipc/dureAgentRuntime";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { WorkClaimV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import type { Agent } from "@/types";

interface AboutLaunchOption {
	readonly value: string | null;
	readonly label: string;
	readonly unavailableReason?: string;
	readonly restarts?: true;
	readonly restartsBecause?: string;
}

export interface AboutLaunchField {
	readonly display: string;
	readonly editable: boolean;
	readonly checkedValue: string | null;
	readonly options: readonly AboutLaunchOption[];
	readonly busy: boolean;
	readonly status?: string;
	readonly effect?: string;
	readonly warning?: string;
	readonly waiting?: string;
	readonly footerNote?: string;
}

export interface AboutLaunchFacts {
	readonly model?: AboutLaunchField;
	readonly effort?: AboutLaunchField;
	readonly error?: string;
	readonly errorTitle?: string;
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

/** Resolves the Model and Effort rows for the About tab from the pane's live
 * launch selection surface, falling back to plain read-only text from the
 * store's last committed launch selection when the pane is not mounted here.
 * Any unknown fact is omitted. */
export function resolveAboutLaunchFacts({
	presentation,
	fallbackSelection,
}: {
	presentation?: AgentLaunchSelectionPresentationV1;
	fallbackSelection?: Pick<DureAgentRuntimeLaunchSelectionV1, "model" | "effort">;
}): AboutLaunchFacts {
	if (!presentation) {
		const model = fallbackSelection?.model
			? {
					display: humanizeModelId(fallbackSelection.model),
					editable: false,
					checkedValue: fallbackSelection.model,
					options: [],
					busy: false,
				}
			: undefined;
		const effort = fallbackSelection?.effort
			? {
					display: humanizeEffort(fallbackSelection.effort),
					editable: false,
					checkedValue: fallbackSelection.effort,
					options: [],
					busy: false,
				}
			: undefined;
		return {
			...(model ? { model } : {}),
			...(effort ? { effort } : {}),
		};
	}

	const selection = presentation.pending
		? { ...presentation.pending.selection, loaded: true }
		: presentation;
	const busy = presentation.switching || presentation.busy === true;
	const catalogStatus =
		presentation.catalog.status === "loading"
			? t("agents.runtime.modelsLoading")
			: presentation.catalog.status === "failed"
				? t("agents.runtime.modelsLoadFailed")
				: undefined;

	const autoOption = (label: string, current: string | null): AboutLaunchOption => ({
		value: null,
		label,
		...(presentation.restartsAfterTurn !== undefined
			? { unavailableReason: presentation.restartsAfterTurn }
			: presentation.nextTurn && selection.loaded && current !== null
				? { restarts: true as const }
				: {}),
	});

	const restarts = presentation.keepsConversation
		? t("agents.runtime.pickRestarts")
		: t("agents.runtime.pickRestartsAgent");
	const turnSettingEffect = presentation.nextTurn
		? t("agents.runtime.pickAppliesNextTurn")
		: restarts;
	const pickNote = presentation.nextTurn
		? {
				next_turn: t("agents.runtime.fromNextTurn"),
				this_turn: t("agents.runtime.fromThisTurn"),
				not_taken: t("agents.runtime.pickNotTaken"),
			}[presentation.nextTurn.state]
		: undefined;
	const pickNotTaken = presentation.nextTurn?.state === "not_taken";

	const selectedEffort = presentation.effortOptions.find(
		(option) => option.value === selection.effort,
	);
	const selectedEffortLabel = selectedEffort?.label ?? selection.effort;
	const selectedModel = presentation.modelOptions.find(
		(option) => option.value === selection.model,
	);

	const hasModel =
		presentation.modelOptions.length > 0 ||
		presentation.catalog.offered ||
		selection.model !== null ||
		presentation.observedModel !== null;
	const modelEditable =
		presentation.modelOptions.length > 0 || presentation.catalog.offered;
	const modelWaiting = presentation.nextTurn?.modelWaiting;
	const model: AboutLaunchField | undefined = hasModel
		? {
				display: selection.loaded
					? (selectedModel?.label ??
						(selection.model !== null
							? humanizeModelId(selection.model)
							: presentation.observedModel !== null
								? humanizeModelId(presentation.observedModel)
								: t("agents.quickDispatch.autoModel")))
					: presentation.observedModel !== null
						? humanizeModelId(presentation.observedModel)
						: t("agents.quickDispatch.autoModel"),
				editable: modelEditable,
				checkedValue: selection.loaded ? selection.model : null,
				options: [
					autoOption(t("agents.quickDispatch.autoModel"), selection.model),
					...presentation.modelOptions.map((option) =>
						option.restarts && selectedEffortLabel !== null
							? {
									...option,
									restartsBecause: t("agents.runtime.optionRestartsEffort", {
										effort: selectedEffortLabel,
									}),
								}
							: option,
					),
				],
				busy,
				status: presentation.pending
					? t("agents.runtime.settingsPending")
					: catalogStatus,
				effect: modelWaiting ? undefined : turnSettingEffect,
				warning:
					presentation.modelQuotaNote ??
					(modelWaiting && pickNotTaken ? pickNote : undefined),
				waiting: modelWaiting && !pickNotTaken ? pickNote : undefined,
				footerNote: presentation.modelRuntimeNote,
			}
		: undefined;

	const hasEffort =
		presentation.effortOptions.length > 0 ||
		selection.effort !== null ||
		presentation.catalog.offered;
	const effortEditable =
		presentation.effortOptions.length > 0 || presentation.catalog.offered;
	const effortWaiting = presentation.nextTurn?.effortWaiting;
	const effort: AboutLaunchField | undefined = hasEffort
		? {
				display: selection.loaded
					? (selectedEffort?.label ??
						(selection.effort !== null
							? humanizeEffort(selection.effort)
							: t("agents.quickDispatch.autoEffort")))
					: t("agents.quickDispatch.autoEffort"),
				editable: effortEditable,
				checkedValue: selection.loaded ? selection.effort : null,
				options: [
					autoOption(t("agents.quickDispatch.autoEffort"), selection.effort),
					...presentation.effortOptions,
				],
				busy,
				status: presentation.pending
					? t("agents.runtime.settingsPending")
					: catalogStatus,
				effect: effortWaiting ? undefined : turnSettingEffect,
				warning: effortWaiting && pickNotTaken ? pickNote : undefined,
				waiting: effortWaiting && !pickNotTaken ? pickNote : undefined,
			}
		: undefined;

	return {
		...(model ? { model } : {}),
		...(effort ? { effort } : {}),
		...(presentation.error
			? {
					error: presentation.errorMessage ?? t("agents.runtime.switchFailed"),
					errorTitle: presentation.error,
				}
			: {}),
	};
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
