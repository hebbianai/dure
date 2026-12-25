// Pure About-tab model and backend runtime actions for the Work right side (#2651).
// Model/Effort edits go through the launch selection change every surface
// shares (`requestAgentLaunchSelectionChange`), naming the agent's backend, so
// About never depends on an open pane in Spaces and keeps a working agent's
// change as the pane does (#3902).
import {
	AmbiguousAgentRuntimeTargetError,
	agentTargetBackendProfileId,
	resolveBackendAgentTarget,
} from "@/lib/agents/agentBackendProfile";
import { isSwitchUnderWay } from "@/lib/agents/accountSwitchFailure";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { agentSourcePanelId } from "@/lib/agents/agentCredentialPort";
import { agentRuntimeLaunchFailure } from "@/lib/agents/agentRuntimeLaunchSelection";
import { requestAgentLaunchSelectionChange } from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionBackendProfileId,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { resolveTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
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
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { WorkClaimV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import { cancelDeferredCredentialSwitch } from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { getManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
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
	/** `display` and `checkedValue` are a choice kept for when the agent
	 * rests, not what it runs on now: `display` reads "→ Sonnet", as the
	 * account row does for a switch that waits. */
	readonly kept?: true;
}

type AboutLaunchSelection = Pick<
	DureAgentRuntimeLaunchSelectionV1,
	"model" | "effort"
>;

/** The change kept for a working agent until it rests (#3902). */
export interface AboutKeptChange {
	readonly requestId: string;
	/** The model and effort it starts with then, when it changes either. */
	readonly selection?: AboutLaunchSelection;
	/** Why it could not be applied, as its queue recorded it. */
	readonly failure?: string;
}

/** `agent`'s kept change. A switch its backend already admitted is under way
 * rather than kept: the account row says what that one waits on. */
export function aboutKeptChange(
	agent: Pick<Agent, "pendingCredentialSwitch">,
): AboutKeptChange | undefined {
	const intent = agent.pendingCredentialSwitch;
	if (!intent || isSwitchUnderWay(intent.lastError)) return undefined;
	return {
		requestId: intent.requestId,
		...(intent.targetLaunchSelection
			? { selection: intent.targetLaunchSelection }
			: {}),
		...(intent.lastError ? { failure: intent.lastError } : {}),
	};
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
 * on an open pane. Any unknown fact is omitted. A row whose kept choice
 * (`kept`) differs from what the agent runs on shows that choice. */
export function resolveAboutLaunchFacts({
	provider,
	selection,
	kept,
	catalog,
	catalogLoading = false,
	catalogError = false,
	editable,
	busy = false,
}: {
	provider: Provider;
	selection?: AboutLaunchSelection;
	kept?: AboutLaunchSelection;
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
	const shown = kept ?? selection;
	const isKept = (field: keyof AboutLaunchSelection) =>
		kept !== undefined && kept[field] !== (selection?.[field] ?? null);
	const shownAs = (field: keyof AboutLaunchSelection, name: string) =>
		isKept(field)
			? {
					display: t("agents.account.switchTarget", { name }),
					kept: true as const,
				}
			: { display: name };
	const selectedModelValue = shown?.model ?? null;
	const effortOptions = catalogEffortOptions(
		provider,
		models,
		selectedModelValue,
	);
	const catalogStatus = catalogLoading
		? t("common.loading")
		: catalogError
			? t("agents.catalog.loadFailed")
			: undefined;

	const selectedModelOption = modelMenu.options.find(
		(option) => option.value === selectedModelValue,
	);
	const hasModel = editable || selectedModelValue !== null;
	const model: AboutLaunchField | undefined = hasModel
		? {
				...shownAs(
					"model",
					selectedModelOption?.label ??
						(selectedModelValue !== null
							? humanizeModelId(selectedModelValue)
							: t("agents.quickDispatch.autoModel")),
				),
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

	const selectedEffortValue = shown?.effort ?? null;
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
				...shownAs(
					"effort",
					selectedEffortOption?.label ??
						(selectedEffortValue !== null
							? humanizeEffort(selectedEffortValue)
							: t("agents.quickDispatch.autoEffort")),
				),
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

export interface InspectedAgentLaunchSelection {
	readonly launchSelection: DureAgentRuntimeLaunchSelectionV1;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface AboutComputerChoice {
	readonly backendProfileId: string;
	readonly label: string;
}

export type AboutActionTarget =
	| { readonly kind: "resolved"; readonly backendProfileId: string }
	| {
			readonly kind: "choose_computer";
			readonly choices: readonly AboutComputerChoice[];
	  }
	| { readonly kind: "duplicate_target" }
	| { readonly kind: "unavailable" };

function computerLabelOf(
	agent: Agent,
	backendProfileId: string,
	projects: readonly {
		readonly id: string;
		readonly kind: string;
		readonly sshHostId?: string;
	}[],
	sshHosts: readonly {
		readonly id: string;
		readonly name?: string;
		readonly host?: string;
	}[],
): string {
	if (backendProfileId === LOCAL_BACKEND_PROFILE) {
		return t("common.backend.thisComputer");
	}
	const project = projects.find((each) => each.id === agent.projectId);
	const hostId =
		project?.sshHostId ??
		(agent.runtimeBinding?.source === "ssh"
			? agent.runtimeBinding.hostId
			: undefined);
	const host = hostId
		? sshHosts.find((each) => each.id === hostId)
		: undefined;
	return host?.name?.trim() || host?.host?.trim() || hostId || backendProfileId;
}

/** Resolves which backend an About action (Model/Effort or Stop) may target:
 * - Matches both backend profile and agent ID when `agent` (or an explicit
 *   choice) identifies a backend, returning `"duplicate_target"` if more than
 *   one store entry matches that same `(backendProfileId, agentId)` pair.
 * - When `agent` is missing a recorded backend profile, checks entries sharing
 *   `agent.id`: if there are at least two distinct candidate computers with no
 *   duplicate on the same computer, returns `"choose_computer"` so Work asks
 *   the person which computer; if any two entries share a computer, returns
 *   `"duplicate_target"`; otherwise returns `"unavailable"`.
 * Never falls back to a first match. */
export function resolveAboutActionTarget({
	agent,
	agents,
	projects,
	sshHosts,
	overrideBackendProfileId,
	requireTransitionRoute = false,
}: {
	agent: Agent;
	agents: readonly Agent[];
	projects: readonly AgentRuntimeProjectionProjectV1[];
	sshHosts: readonly {
		readonly id: string;
		readonly name?: string;
		readonly host?: string;
	}[];
	overrideBackendProfileId?: string;
	requireTransitionRoute?: boolean;
}): AboutActionTarget {
	const profileOf = (candidate: Agent) => {
		if (requireTransitionRoute) {
			const project = projects.find((each) => each.id === candidate.projectId);
			return agentRuntimeTransitionBackendProfileId(candidate, project);
		}
		return agentTargetBackendProfileId(candidate, projects);
	};

	const requestedProfile = overrideBackendProfileId ?? profileOf(agent);
	if (requestedProfile !== undefined) {
		const resolved = resolveBackendAgentTarget(
			agents,
			projects,
			agent.id,
			requestedProfile,
		);
		if (resolved.kind === "ambiguous") {
			return { kind: "duplicate_target" };
		}
		return { kind: "resolved", backendProfileId: requestedProfile };
	}

	const sameId = agents.filter((candidate) => candidate.id === agent.id);
	const choices: AboutComputerChoice[] = [];
	const seenProfiles = new Set<string>();
	for (const candidate of sameId) {
		const candidateProfile = profileOf(candidate);
		if (candidateProfile === undefined) continue;
		if (seenProfiles.has(candidateProfile)) {
			return { kind: "duplicate_target" };
		}
		seenProfiles.add(candidateProfile);
		choices.push({
			backendProfileId: candidateProfile,
			label: computerLabelOf(candidate, candidateProfile, projects, sshHosts),
		});
	}
	if (choices.length >= 2) {
		return { kind: "choose_computer", choices };
	}
	return sameId.length > 1
		? { kind: "duplicate_target" }
		: { kind: "unavailable" };
}

/** Reads an agent's committed launch selection and backend route authority
 * directly from its owning backend without requiring an open pane. */
export async function inspectAgentLaunchSelection(
	agentId: string,
	profileId: string,
	createClient: typeof createDureAgentRuntimeClient = createDureAgentRuntimeClient,
): Promise<InspectedAgentLaunchSelection | undefined> {
	const client = createClient({ profileId });
	const inspected = await client.inspect(agentId);
	if (inspected.state === "stable") {
		return {
			launchSelection: inspected.launchSelection,
			routeAuthority: inspected.routeAuthority,
		};
	}
	if (inspected.state === "closed" && inspected.source) {
		return {
			launchSelection: inspected.source.launchSelection,
			routeAuthority: inspected.routeAuthority,
		};
	}
	if (inspected.state === "repair_required") {
		const intent = await client.inspectTransitionIntent(inspected);
		return {
			launchSelection: intent.sourceLaunchSelection,
			routeAuthority: inspected.routeAuthority,
		};
	}
	return undefined;
}

/** Updates an agent's model or effort through the launch selection change the
 * pane's pills use, targeting both backend profile and agent ID so two hosts
 * sharing an ID never write to the wrong agent. A working agent's change is
 * kept for when it rests (the store's agent then carries it), built on the
 * change already kept; one that could not be applied gives way to this
 * choice. */
export async function updateAgentLaunchSelection(
	agentId: string,
	field: "model" | "effort",
	value: string | null,
	options: {
		readonly backendProfileId: string;
		readonly expectedRouteAuthority?: DureBackendRouteAuthorityV1;
	},
	request: typeof requestAgentLaunchSelectionChange = requestAgentLaunchSelectionChange,
): Promise<{ readonly error?: string; readonly errorTitle?: string }> {
	try {
		const agent = resolveTargetAgent(agentId, options.backendProfileId);
		const kept = aboutKeptChange(agent);
		if (kept?.failure) cancelDeferredCredentialSwitch(agentId, kept.requestId);
		await request({
			agentId,
			backendProfileId: options.backendProfileId,
			panelId: agentSourcePanelId(agent),
			...(options.expectedRouteAuthority
				? { expectedRouteAuthority: options.expectedRouteAuthority }
				: {}),
			update: (source) => ({ ...source, [field]: value }),
		});
		return {};
	} catch (error) {
		if (error instanceof AmbiguousAgentRuntimeTargetError) {
			return {
				error: t("work.side.about.duplicateTarget"),
				errorTitle: error.message,
			};
		}
		const failure = agentRuntimeLaunchFailure(error);
		return { error: failure.message, errorTitle: failure.detail };
	}
}

/** Drops an agent's kept change, whole: its model, effort and account. One
 * that is being applied right now stays. */
export function cancelAboutKeptChange(
	agentId: string,
	kept: Pick<AboutKeptChange, "requestId">,
): void {
	if (getManagedCredentialSwitchTransition(agentId)) return;
	cancelDeferredCredentialSwitch(agentId, kept.requestId);
}

/** Stops an agent's session while keeping the agent, its conversation, and its
 * folder — the exact `agent_runtime.stop` operation `dure stop --keep` uses.
 * Never guesses `local` for an SSH agent whose backend profile is unknown. */
export async function stopAndKeepAgent(
	agent: Agent,
	createClient: typeof createDureAgentRuntimeClient = createDureAgentRuntimeClient,
	options?: { readonly backendProfileId?: string },
): Promise<{ readonly alreadyStopped: boolean }> {
	const profileId =
		options?.backendProfileId ??
		agentManagerBackendProfileId(agent) ??
		(agent.runtimeBinding?.source === "ssh"
			? undefined
			: LOCAL_BACKEND_PROFILE);
	if (!profileId) {
		throw new AmbiguousAgentRuntimeTargetError();
	}
	const client = createClient({ profileId });
	const inspected = await client.inspect(agent.id);
	if (inspected.state === "closed") {
		return { alreadyStopped: true };
	}
	await client.stop(agent.id, inspected.routeAuthority);
	return { alreadyStopped: false };
}
