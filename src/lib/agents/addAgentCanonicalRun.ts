import { agentRunPresentationRequest } from "@/lib/agents/agentRunPresentation";
import {
	type AgentRunPresentationWorktree,
	agentRunPresentationWorktree,
} from "@/lib/agents/agentRunWorkspacePresentation";
import { resolveAgentRuntimeCredentialPreparation } from "@/lib/agents/agentRuntimeCredentialSwitch";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { onHostBackend } from "@/lib/agents/hostBackendFailure";
import { projectSshHost, resolveProjectBackend } from "@/lib/agents/projectBackend";
import { computePromptIdentity } from "@/lib/agents/promptIdentity";
import {
	presentStructuredRun,
	presentStructuredRunInBackground,
} from "@/lib/agents/structuredRunPresentation";
import {
	ManagedRunPaneCommittedError,
	presentManagedRun,
} from "@/lib/cli/cliManagedRunPresentation";
import { presentManagedRunInBackground } from "@/lib/cli/managedRunBackgroundPresentation";
import { t } from "@/lib/i18n";
import {
	canonicalAddAgentRunIdempotencyKey,
	createDureAgentRunTransport,
	type DureAgentRunPermissionOverrideV1,
	type DureAgentRunResultV1,
	launchedRunFromAgentRunError,
} from "@/lib/ipc/dureAgentRun";
import type { DureAgentRunWorktreeV1 } from "@/lib/ipc/dureAgentRunWorktree";
import {
	assertDureBackendRouteAuthority,
	createDureBackendRequester,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteTarget,
} from "@/lib/ipc/dureBackendRoute";
import { supportsDureProviderCredentialSpawn } from "@/lib/ipc/dureProviderCredentialProfile";
import type { ExistingWorktreeRef } from "@/lib/ipc/git";
import { gitExec } from "@/lib/scm/history/git";
import type { WorktreePlan } from "@/lib/scm/worktrees/worktreePlan";
import { ensureProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import { useStore } from "@/store";
import type { AccountProfile, Project, Provider } from "@/types";

const GIT_OBJECT_ID = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;

export interface CanonicalAddAgentRunPolicy {
	project: Project;
	agentName: string;
	/** `agentName` follows a name somebody gave, so every client shows it. */
	agentNameSupplied?: true;
	provider: Provider;
	/** The login to start on. In a project on this computer, the account
	 * `account` names. In an SSH project, a login its Host's backend
	 * registered (#1432); an `account` there is this computer's, which a
	 * caller attached before it knew the route (see `prepareRunCredential`). */
	accountId: string | null;
	account?: AccountProfile;
	useWorktree: boolean;
	worktreePlan?: WorktreePlan;
	permissionOverride?: DureAgentRunPermissionOverrideV1;
	setupCommand: string | null;
	existingCheckout?: ExistingWorktreeRef;
	prompt?: string;
	model?: string;
	effort?: string;
	/** The shared preference resolver pins Terminal unless Pro opts into Chat. */
	interactionPreference?: "native_cli";
	actionId: string;
	existingWorkspace?: {
		sourceAgentId: string;
		workspaceId: string;
		branch: string;
		executionProfile: AgentExecutionProfileV1;
		providerConversationRef: string | null;
		routeAuthority: DureBackendRouteAuthorityV1;
	};
}

export function supportsCanonicalAddAgentRun(
	input: CanonicalAddAgentRunPolicy,
): boolean {
	if (
		(input.existingCheckout !== undefined &&
			(input.project.kind !== "local" ||
				input.useWorktree ||
				input.existingWorkspace !== undefined ||
				input.setupCommand !== null)) ||
		(input.existingWorkspace !== undefined &&
			(input.useWorktree || input.setupCommand !== null)) ||
		(input.accountId === null && input.account !== undefined) ||
		(input.accountId !== null &&
			(!supportsDureProviderCredentialSpawn(input.provider) ||
				// Whether a Host's backend takes the launch is its route's to
				// say, never the account a caller attached.
				(input.project.kind === "local" &&
					(!input.account ||
						input.account.id !== input.accountId ||
						input.account.provider !== input.provider)))) ||
		(input.setupCommand !== null && !input.useWorktree)
	) {
		return false;
	}
	if (!input.useWorktree) return true;
	return (
		input.worktreePlan?.action === "create-new-branch" ||
		input.worktreePlan?.action === "checkout-existing-branch"
	);
}

async function resolveBaseCommit(
	project: Project,
	baseRef: string | undefined,
): Promise<string> {
	const revision = `${baseRef ?? "HEAD"}^{commit}`;
	const result = await gitExec(project, [
		"rev-parse",
		"--verify",
		revision,
	]);
	const commit = result.stdout.trim();
	if (result.code !== 0 || !GIT_OBJECT_ID.test(commit)) {
		throw new Error("agent_run_worktree_base_invalid");
	}
	return commit;
}

async function registerBackendProject(
	project: Project,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<void> {
	const { promptDigest } = await computePromptIdentity(project.path);
	const request = createDureBackendRequester({
		profileId: routeAuthority.profileId,
		invalidResponseCode: "agent_run_response_invalid",
		invalidResponseMessage: t("ipc.dureRun.invalidResponse"),
		backendChangedCode: "agent_run_backend_changed",
		backendChangedMessage: t("ipc.dureBackend.generationChanged"),
		requestFailedCode: "agent_run_transport_failed",
		requestFailedMessage: t("ipc.dureRun.requestFailed"),
	});
	await request(
		"projects.register",
		{
			schemaVersion: 1,
			projectId: promptDigest.slice("sha256:".length),
			displayName: project.name,
			root: project.path,
		},
		{ kind: "exact", authority: routeAuthority },
	);
}

async function resolveCanonicalWorktree(
	input: CanonicalAddAgentRunPolicy,
): Promise<DureAgentRunWorktreeV1> {
	if (input.existingCheckout) {
		return {
			kind: "existing_checkout",
			reference: { ...input.existingCheckout },
		};
	}
	if (input.existingWorkspace) {
		return {
			kind: "existing_workspace",
			sourceAgentId: input.existingWorkspace.sourceAgentId,
			workspaceId: input.existingWorkspace.workspaceId,
		};
	}
	if (!input.useWorktree) return { kind: "project_root" };
	const plan = input.worktreePlan;
	return {
		kind: "dedicated",
		branch: plan?.branch ?? "",
		...(plan?.action === "checkout-existing-branch"
			? { branchMode: "existing" as const }
			: {}),
		...(plan?.worktreeRoot && plan.worktreeRoot !== ".worktrees/"
			? { checkoutPath: plan.worktreePath }
			: {}),
		baseCommitSha: await resolveBaseCommit(
			input.project,
			plan?.action === "checkout-existing-branch"
				? `refs/heads/${plan.branch}`
				: plan?.baseRef,
		),
	};
}

/** The login a Run starts with, prepared as an account switch on the same
 * backend is: one of this computer's accounts on its own backend, or a login
 * an SSH Host's backend registered there (#1432). Nothing is copied. */
function prepareRunCredential(
	input: CanonicalAddAgentRunPolicy,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<AgentExecutionProfileV1> | AgentExecutionProfileV1 {
	if (input.accountId === null) {
		return input.existingWorkspace?.executionProfile ?? { kind: "provider_default" };
	}
	const prepare = resolveAgentRuntimeCredentialPreparation({
		provider: input.provider,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		action: { targetCredentialId: input.accountId },
		agent: undefined,
		accounts: input.account ? [input.account] : [],
	});
	const prepared = prepare({
		routeAuthority,
		checkpoint: () => {},
		assertRouteAuthority: async () => {
			await assertDureBackendRouteAuthority(routeAuthority);
		},
	});
	if (routeAuthority.target.source !== "ssh" || !input.account) return prepared;
	// This computer's account, attached before the route was known (quick add
	// and quick dispatch take the active one): on a Host's backend its ID
	// names that backend's login of the same name, or else the Run starts on
	// the Host's default login. Nothing is copied there (#1432).
	return prepared.catch((error: unknown) => {
		if (error instanceof Error && error.message === "credential_reference_unavailable")
			return { kind: "provider_default" } as const;
		throw error;
	});
}

/** This computer's backend holds this app's permission setting, so a Run there
 * may leave it out. A Host's backend holds its own: the setting goes along. */
async function runPermissionOverride(
	input: CanonicalAddAgentRunPolicy,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<DureAgentRunPermissionOverrideV1 | undefined> {
	if (input.permissionOverride || routeAuthority.target.source === "local") {
		return input.permissionOverride;
	}
	await ensureProviderLaunchDefaultsProjection();
	return useStore.getState().skipPermissions[input.provider]
		? "bypass_approvals"
		: "require_approvals";
}

/** Single authority for the transport wire request shared by the pane and
 * background presentations of a canonical Run. */
async function buildCanonicalRunRequest(
	input: CanonicalAddAgentRunPolicy,
	routeAuthority: DureBackendRouteAuthorityV1,
	permissionOverride: DureAgentRunPermissionOverrideV1 | undefined,
) {
	const executionProfile = await prepareRunCredential(input, routeAuthority);
	const worktree = await resolveCanonicalWorktree(input);
	return {
		projectPath: input.project.path,
		providerId: input.provider,
		executionProfile,
		agentName: input.agentName,
		...(input.agentNameSupplied ? { agentNameSupplied: true as const } : {}),
		worktree,
		...(input.existingWorkspace
			? {
					providerConversationRef:
						input.existingWorkspace.providerConversationRef,
				}
			: {}),
		...(permissionOverride ? { permissionOverride } : {}),
		...(input.setupCommand ? { setupCommand: input.setupCommand } : {}),
		...(input.prompt ? { prompt: input.prompt } : {}),
		...(input.model ? { model: input.model } : {}),
		...(input.effort ? { effort: input.effort } : {}),
		...(input.interactionPreference
			? { interactionPreference: input.interactionPreference }
			: {}),
		idempotencyKey: canonicalAddAgentRunIdempotencyKey(input.actionId),
	};
}

type CanonicalAgentRunRequest = Parameters<
	ReturnType<typeof createDureAgentRunTransport>["run"]
>[0];

/** One caller-owned action with every mutable launch input resolved exactly
 * once. Reusing this value retries the backend's immutable Run verbatim. */
export interface PreparedCanonicalAddAgentRun {
	readonly input: CanonicalAddAgentRunPolicy;
	readonly request: CanonicalAgentRunRequest;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

/** Prepares a new agent's Run on the backend that runs its project's agents.
 * Null when the app starts this agent itself: its SSH Host has no backend, or
 * the launch is one no backend takes. A Host whose backend can't be used
 * rejects either way. */
export async function prepareCanonicalAddAgentRun(
	input: CanonicalAddAgentRunPolicy,
): Promise<PreparedCanonicalAddAgentRun | null> {
	const supported = supportsCanonicalAddAgentRun(input);
	if (!supported && input.project.kind === "local") return null;
	// Own the submitted values before route or credential resolution can yield.
	input = structuredClone(input);
	const host = projectSshHost(input.project);
	const routeAuthority =
		input.existingWorkspace?.routeAuthority ??
		(await onHostBackend(host, () => resolveProjectBackend(input.project)));
	if (!routeAuthority || !supported) return null;
	// Asks this computer's backend, whose failure is not the Host's.
	const permission = await runPermissionOverride(input, routeAuthority);
	return {
		input,
		routeAuthority,
		request: await onHostBackend(
			host,
			() => buildCanonicalRunRequest(input, routeAuthority, permission),
			routeAuthority.profileId,
		),
	};
}

function errorCode(cause: unknown): string | undefined {
	const candidate =
		typeof cause === "object" && cause !== null
			? (cause as { code?: unknown }).code
			: undefined;
	return typeof candidate === "string" ? candidate : undefined;
}

/** Only an explicitly recoverable result retains the caller's prepared action. */
export function shouldRetryCanonicalAddAgentAction(cause: unknown): boolean {
	if (typeof cause !== "object" || cause === null) return false;
	const details = (cause as { details?: unknown }).details;
	return (
		typeof details === "object" &&
		details !== null &&
		(details as { retry?: unknown }).retry === "same_intent"
	);
}

/** Runs the canonical transport request, admitting the project on demand:
 * registration happens only when the preview reports the project unknown,
 * then the run retries once. Registering unconditionally conflicts on
 * machines where the same root is already registered under another id
 * (CLI registrations, older runs) — resolvable projects must not pay a
 * registration round-trip at all. */
async function runAdmittedCanonicalRequest(
	project: Project,
	request: CanonicalAgentRunRequest,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<DureAgentRunResultV1> {
	const transport = createDureAgentRunTransport();
	try {
		return await transport.run(request, routeAuthority);
	} catch (cause) {
		if (errorCode(cause) !== "agent_spawn_project_not_found") throw cause;
		try {
			await registerBackendProject(project, routeAuthority);
		} catch (registerCause) {
			// Losing the registration race (or the root already being owned by
			// another id) still means the path is resolvable now — the retry
			// below settles it by path. Anything else is a real failure.
			if (
				errorCode(registerCause) !== "backend_project_registration_conflict"
			) {
				throw registerCause;
			}
		}
		return await transport.run(request, routeAuthority);
	}
}

interface ExecutedCanonicalAddAgentRun {
	readonly run: DureAgentRunResultV1;
	readonly presentationWorktree: AgentRunPresentationWorktree;
}

async function executePreparedCanonicalAddAgentRun(
	prepared: PreparedCanonicalAddAgentRun,
): Promise<ExecutedCanonicalAddAgentRun> {
	const { input, request } = prepared;
	const existingWorkspace = input.existingWorkspace
		? {
				sourceAgentId: input.existingWorkspace.sourceAgentId,
				branch: input.existingWorkspace.branch,
			}
		: undefined;
	let run: DureAgentRunResultV1;
	try {
		run = await runAdmittedCanonicalRequest(
			input.project,
			request,
			prepared.routeAuthority,
		);
	} catch (cause) {
		if (
			errorCode(cause) !== "agent_run_backend_changed" &&
			errorCode(cause) !== "backend_transport_authority_changed" &&
			errorCode(cause) !== "backend_transport_generation_changed"
		) {
			throw cause;
		}
		const successor = await resolveSelectedDureBackendRouteAuthority(
			prepared.routeAuthority.profileId,
		);
		if (
			successor.backend.id !== prepared.routeAuthority.backend.id ||
			!sameDureBackendRouteTarget(
				successor.target,
				prepared.routeAuthority.target,
			)
		) {
			throw cause;
		}
		run = await runAdmittedCanonicalRequest(input.project, request, successor);
	}
	return {
		run,
		presentationWorktree: agentRunPresentationWorktree(
			run.worktree,
			existingWorkspace,
		),
	};
}

/** Where a canonical run should open its pane: a space plus the window that
 * hosts it, both resolved at presentation time. */
export interface CanonicalRunPaneTarget {
	spaceId: string;
	windowLabel: string;
	referencePanelId?: string;
	position?: PanelPosition;
}

export interface CanonicalAddAgentPresentationResult {
	readonly run: DureAgentRunResultV1;
	readonly disposition: "pane" | "background";
}

class CanonicalAddAgentProjectionError extends Error {
	readonly code = "agent_run_projection_failed";
	readonly details: {
		readonly retry: "same_intent";
		readonly operationId: string;
		readonly agentId: string;
	};
	readonly projectionFailure: unknown;

	constructor(run: DureAgentRunResultV1, projectionFailure: unknown) {
		super(
			`agent_run_projection_failed: ${projectionFailure instanceof Error ? `${projectionFailure.name}: ${projectionFailure.message}` : String(projectionFailure)}`,
		);
		this.name = "CanonicalAddAgentProjectionError";
		this.details = {
			retry: "same_intent",
			operationId: run.operationId,
			agentId: run.agentId,
		};
		this.projectionFailure = projectionFailure;
	}
}

/** Canonical Run that opens the agent's pane in the target space, or with a
 * null target projects it into the store only (no pane, space mount or
 * attachment wait). Any presentation failure (window changed, space gone,
 * attachment timeout) falls back to that pane-less projection so a pane
 * problem can never fail an already-successful spawn — the agent then appears
 * in the Spaces navigator's unopened list instead. Null, with nothing started,
 * when the app starts this agent itself (`prepareCanonicalAddAgentRun`). */
export async function runCanonicalAddAgentPresenting(
	input: CanonicalAddAgentRunPolicy,
	paneTarget: CanonicalRunPaneTarget | null,
): Promise<CanonicalAddAgentPresentationResult | null> {
	const prepared = await prepareCanonicalAddAgentRun(input);
	return (
		prepared && runPreparedCanonicalAddAgentPresenting(prepared, paneTarget)
	);
}

async function presentCanonicalAddAgentRun(
	run: DureAgentRunResultV1,
	presentationWorktree: AgentRunPresentationWorktree,
	input: CanonicalAddAgentRunPolicy,
	route: DureBackendRouteAuthorityV1,
	paneTarget: CanonicalRunPaneTarget | null,
): Promise<CanonicalAddAgentPresentationResult> {
	// The app made this Agent now: its row in Work stands by this moment
	// until it has words for the person.
	const shown = {
		projectPath: input.project.path,
		presentationWorktree,
		startedAtMs: Date.now(),
	};
	if (paneTarget) {
		try {
			const target = {
				...shown,
				spaceId: paneTarget.spaceId,
				windowLabel: paneTarget.windowLabel,
				...(paneTarget.position ? { position: paneTarget.position } : {}),
				...(paneTarget.referencePanelId
					? { referencePanelId: paneTarget.referencePanelId }
					: {}),
			};
			if (run.interactionProfile === "structured_protocol") {
				await presentStructuredRun(run, {
					...target,
					executionTarget: route.target,
				});
			} else {
				await presentManagedRun(
					agentRunPresentationRequest(run, { ...target, route }),
				);
			}
			return { run, disposition: "pane" };
		} catch (cause) {
			if (cause instanceof ManagedRunPaneCommittedError) {
				console.error(
					"[canonicalRun] pane committed; attachment confirmation failed",
					cause.attachmentFailure,
				);
				return { run, disposition: "pane" };
			}
			console.error(
				"[canonicalRun] pane presentation failed; falling back to the background projection",
				cause,
			);
		}
	}
	try {
		if (run.interactionProfile === "structured_protocol") {
			await presentStructuredRunInBackground(run, {
				...shown,
				executionTarget: route.target,
			});
		} else {
			await presentManagedRunInBackground(run, { ...shown, route });
		}
	} catch (cause) {
		throw new CanonicalAddAgentProjectionError(run, cause);
	}
	return { run, disposition: "background" };
}

export async function runPreparedCanonicalAddAgentPresenting(
	prepared: PreparedCanonicalAddAgentRun,
	paneTarget: CanonicalRunPaneTarget | null,
): Promise<CanonicalAddAgentPresentationResult> {
	const { input, routeAuthority: route } = prepared;
	let executed: ExecutedCanonicalAddAgentRun;
	try {
		executed = await onHostBackend(
			projectSshHost(input.project),
			() => executePreparedCanonicalAddAgentRun(prepared),
			route.profileId,
		);
	} catch (cause) {
		const launchedRun = launchedRunFromAgentRunError(cause);
		if (launchedRun) {
			// The runtime is already live (e.g. sitting behind a folder-trust prompt).
			// Open or project its pane so the person can inspect and answer it, while
			// still surfacing the prompt-delivery error to the caller.
			try {
				const existingWorkspace = input.existingWorkspace
					? {
							sourceAgentId: input.existingWorkspace.sourceAgentId,
							branch: input.existingWorkspace.branch,
						}
					: undefined;
				const presentationWorktree = agentRunPresentationWorktree(
					launchedRun.worktree,
					existingWorkspace,
				);
				await presentCanonicalAddAgentRun(
					launchedRun,
					presentationWorktree,
					input,
					route,
					paneTarget,
				);
			} catch (presentationCause) {
				console.error(
					"[canonicalRun] failed to present launched agent after prompt_delivery_uncertain",
					presentationCause,
				);
			}
		}
		throw cause;
	}
	return presentCanonicalAddAgentRun(
		executed.run,
		executed.presentationWorktree,
		input,
		route,
		paneTarget,
	);
}
