import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import type { ChosenPlace } from "../../../cli/lib/contracts/start-place.mjs";
import type { ProviderNotice } from "../../../cli/lib/contracts/launch-provider.mjs";
import type { WorkLevelRequest } from "../../../cli/lib/contracts/work-level-launch.mjs";
import type { AgentStartRequestV1 } from "@/lib/ipc/dureAgentStart";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { AccountChoice, AccountNotice } from "../../../cli/lib/contracts/launch-account.mjs";
import type { LaunchAccountNotice } from "./launchAccountNotice";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import type { CloudPlace } from "./cloudPlace";
import type { LaunchProviderNotice } from "./launchProviderNotice";
import type { StartPlaceNotice } from "./startPlaceNotice";
import type { Provider } from "@/types";
import type { LaunchPermissionSelection } from "@/lib/agents/providerPermissions";
import type { ComposerDraft } from "@/lib/team/composerDrafts";

export const NEW_AGENT_DRAFT = "work:new-agent";

/** Preserve the destination's words and files; moving is never a send. */
export function appendNewAgentDraft(
	target: ComposerDraft,
	source: ComposerDraft,
): Partial<ComposerDraft> {
	return {
		body: [target.body, source.body].filter(Boolean).join("\n\n"),
		files: [...target.files, ...source.files],
	};
}

/** An uncertain or ended agent is not a current project lead. */
export function onlyCurrentLead<
	T extends { projectId?: string; lead: boolean; current: boolean },
>(projectId: string | null, agents: readonly T[]): T | undefined {
	if (!projectId) return undefined;
	const leads = agents.filter(
		(agent) => agent.projectId === projectId && agent.lead && agent.current,
	);
	return leads.length === 1 ? leads[0] : undefined;
}

/** A known exhausted window blocks a new start until it resets. */
export function accountAtLimit(
	windows: readonly (
		| { usedPercent: number; resetsAtMs: number | null }
		| null
		| undefined
	)[],
	nowMs: number,
): boolean {
	return windows.some(
		(window) =>
			window &&
			window.usedPercent >= 100 &&
			(window.resetsAtMs === null || window.resetsAtMs > nowMs),
	);
}

/** Where in its folder's repository a new agent works: a worktree of its own,
 * from the current commit or a branch's; the folder's own checkout; or a
 * worktree that is there already. */
export type NewAgentCheckout =
	| { kind: "new"; baseBranch?: string }
	| { kind: "own" }
	| { kind: "existing"; path: string; branch: string };

/** Each project's or picked folder's checkout, by `checkoutKey` (newAgentCheckout.ts). */
export type NewAgentCheckouts = Readonly<Record<string, NewAgentCheckout>>;

export interface NewAgentChoices {
	projectId: string | null;
	folderPath?: string;
	/** Whether the picked folder itself holds a repository, as its picker saw. */
	folderIsRepo?: boolean;
	checkouts?: NewAgentCheckouts;
	hostId: string | null;
	cloud?: CloudPlace;
	/** Dure decides at the start: the provider's cloud, or this computer. */
	cloudIfPossible?: true;
	/** The repository whose lasting choice, not a pick, is the reason for that;
	 * empty while only the start learned of the choice. */
	cloudSetFor?: string;
	/** The person picked where this start runs, so no lasting choice decides. */
	placeChosen?: true;
	provider: Provider;
	/** The displayed provider is only a preview until prepareOnly resolves Auto. */
	autoProvider?: boolean;
	/** Only explicit pins live on the draft. The preview adds its revision at submission. */
	workLevel?: WorkLevelRequest;
	workLevelRoute?: DureBackendRouteAuthorityV1;
	/** Keep the same terminal requirement from the suggestion through apply. */
	interactionPreference?: "native_cli";
	accountId: string | null;
	/** Only the app's own selection may move: the one New opens with, and the one
	 * another provider or computer brings. An older saved pick stays fixed. */
	accountChoice?: AccountChoice;
	model: string | null;
	effort: string | null;
	permission: LaunchPermissionSelection;
	name: string | null;
	reportsTo: string | null;
}

/** Ignore a changing suggestion while keeping every explicit launch choice. */
export function workLevelPins(level: NewAgentChoices["workLevel"]) {
	if (!level) return;
	const { kind, executionProfile, providerId } = level;
	return { kind, providerId, executionProfile };
}

export function launchIntent(choices: NewAgentChoices) {
	if (!choices.autoProvider) return choices;
	const { workLevel, workLevelRoute: _route, ...intent } = choices;
	if (!workLevel) return { ...intent, provider: "auto" };
	return { ...intent, provider: "auto", workLevel: workLevelPins(workLevel) };
}

/** A place on another computer must not carry a local login or parent with it. */
export function changeNewAgentChoices(
	current: NewAgentChoices,
	patch: Partial<NewAgentChoices>,
): NewAgentChoices {
	const moved = patch.hostId !== undefined && patch.hostId !== current.hostId;
	const providerChanged =
		patch.provider !== undefined && patch.provider !== current.provider;
	return {
		...current,
		...(moved
			? {
					projectId: null,
					folderPath: undefined,
					reportsTo: null,
				}
			: {}),
		// That pick is gone, so it no longer stands against a lasting choice.
		...(moved || (providerChanged && (current.cloudIfPossible || current.cloud))
			? { placeChosen: undefined }
			: {}),
		...(moved || providerChanged
			? {
					accountId: null,
					model: null,
					effort: null,
					permission: "inherit" as const,
				}
			: {}),
		...(moved && current.workLevel ? { workLevel: { kind: current.workLevel.kind }, workLevelRoute: undefined } : {}),
		...(current.workLevel && (patch.autoProvider === false || patch.model || patch.cloud || patch.cloudIfPossible)
			? { workLevel: undefined, workLevelRoute: undefined }
			: {}),
		...(moved || providerChanged || patch.cloud
			? { cloudIfPossible: undefined }
			: {}),
		...(moved || providerChanged || patch.cloud || "cloudIfPossible" in patch
			? { cloudSetFor: undefined }
			: {}),
		...(moved || providerChanged || patch.cloudIfPossible
			? { cloud: undefined }
			: current.cloud &&
					((patch.accountId !== undefined &&
						patch.accountId !== current.accountId) ||
						(patch.projectId !== undefined &&
							patch.projectId !== current.projectId) ||
						("folderPath" in patch && patch.folderPath !== current.folderPath))
				? { cloud: { kind: "cloud" as const } }
				: {}),
		...("folderPath" in patch ? { folderIsRepo: undefined } : {}),
		...patch,
		...(patch.autoProvider || patch.accountChoice === "app_selected" || moved || providerChanged
			? { accountChoice: "app_selected" as const }
			: patch.accountId !== undefined
				? { accountChoice: "fixed" as const }
				: {}),
	};
}

export interface StartNewAgentRequest extends NewAgentChoices {
	/** A person explicitly chose this registered login after an Auto refusal. */
	manualLogin?: AgentExecutionProfileV1;
	requestId: string;
	/** Reopening an unsettled request only reads its receipt. */
	checkOnly?: boolean;
	/** A press on the alternative offered for a kept cloud start. */
	startOn?: string;
	body: string;
	files: readonly TeamDraftFile[];
}

export interface PreparedNewAgent {
	route: DureBackendRouteAuthorityV1;
	body: AgentStartRequestV1;
	accountNotice?: AccountNotice;
	providerNotice?: ProviderNotice;
	/** Dure's one decision for a start that asked for the cloud if possible. */
	chosenPlace?: ChosenPlace;
	/** What `askCloudOffer` sends once the start is through, where only the
	 * person's choice was missing. Not read back from a kept attempt. */
	cloudOffer?: Record<string, unknown>;
}

export interface StartedNewAgent {
	requestId: string;
	agentId: string;
	name: string;
	profile: string;
	conversation: string;
	seq: number;
	place: string;
	/** Distinct worktree path when the agent launched in a separate copy. */
	worktreePath?: string;
	/** True when the agent launched in a cloud destination. */
	cloud?: true;
	accountNotice?: LaunchAccountNotice;
	providerNotice?: LaunchProviderNotice;
	placeNotice?: StartPlaceNotice;
	/** The start stayed here only because nobody chose the cloud. */
	cloudOffer?: { provider: Provider; body: Record<string, unknown> };
}
