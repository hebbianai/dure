import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
	type AgentRunPresentationWorktree,
	snapshotAgentRunPresentationWorktree,
} from "@/lib/agents/agentRunWorkspacePresentation";
import {
	enterRunPresentationOrder,
	type RunPresentationTurn,
} from "@/lib/agents/runPresentationOrder";
import {
	ensureRunProject,
	resolveRunPresentationProject,
} from "@/lib/agents/runPresentationProject";
import { rereadRunOnConflict } from "@/lib/agents/runRuntimeReread";
import {
	presentationSshHostId,
	resolveBackendPresentationSshHost,
} from "@/lib/cli/backendPresentationTarget";
import { claimCliRequest } from "@/lib/cli/cliRequestBroker";
import { resolveManagedRunLaunchKey } from "@/lib/cli/managedRunLaunchKey";
import {
	CliManagedRunPresentationError,
	type CliManagedRunPresentationRequest,
	type CliManagedRunPresentationState,
	failCliManagedRunPresentation,
	type ManagedRunPresentationBinding,
	type ManagedRunProjectionInput,
	parseCliManagedRunPresentationRequest,
	projectManagedRunPresentationAgent,
	requireManagedRunPresentationGeneration,
} from "@/lib/cli/managedRunPresentationModel";
import { waitForExactHmuxPaneAttachment } from "@/lib/hmux/hmuxPaneAttachment";
import { wakeRestingSpace } from "@/lib/workspace/desktop/spacesRest";
import {
	inspectHmuxSessionsExact,
	sessionFromExactHmuxInspection,
} from "@/lib/hmux/identity/exactHmuxSessionInspection";
import { hmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { type HmuxSessionSummary, hmux } from "@/lib/ipc";
import {
	hmuxManagedBinding,
	remoteHmuxManagedBinding,
} from "@/lib/terminal/terminalBinding";
import { requestDesktopPrewarm } from "@/lib/workspace/desktop/desktopPrewarm";
import { openRunAgentPanel, resolvePaneById } from "@/lib/workspace/dock";
import { waitForDesktopDockview } from "@/lib/workspace/dock/dockRegistry";
import type {
	WorkerColumnAdmission,
	WorkerPaneUnplaced,
} from "@/lib/workspace/dock/workerColumnPlacement";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import { spaceWindowAccepts } from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

export type ManagedRunPanePresentationRequest =
	CliManagedRunPresentationRequest & {
		panePosition?: PanelPosition;
		presentationWorktree?: AgentRunPresentationWorktree;
	};

export interface ManagedRunPaneCommit {
	readonly spaceId: string;
	readonly desktopId: string;
	readonly panelId: string;
	readonly agentId: string;
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly runtime: "hmux_managed_v1";
	readonly outcome: "created" | "reused";
}

/** A presented Run that got no pane: its Agent is in the store, and the Run
 * continues without a pane (#1304). */
interface ManagedRunUnplaced {
	readonly unplaced: WorkerPaneUnplaced["unplaced"];
	readonly agentId: string;
	readonly sessionId: string;
}

/** The Dockview commit already happened; only the bounded attachment
 * confirmation failed. Callers must not reinterpret this as a pane-less
 * presentation and open a second/background path. */
export class ManagedRunPaneCommittedError extends CliManagedRunPresentationError {
	readonly phase = "pane_committed" as const;

	constructor(
		readonly pane: ManagedRunPaneCommit,
		readonly attachmentFailure: unknown,
	) {
		const failure = errorPayload(attachmentFailure);
		super(failure.code, failure.message);
		this.name = "ManagedRunPaneCommittedError";
	}
}

export interface CliManagedRunPresentationDependencies {
	claim(reqId: string): Promise<boolean>;
	/** Reads the Agent from its backend once when its record refuses the Run. */
	refreshRuntime?: typeof rereadRunOnConflict;
	windowLabel(): string;
	readState(): CliManagedRunPresentationState;
	setState(
		project: (
			state: CliManagedRunPresentationState,
		) => Partial<CliManagedRunPresentationState>,
	): void;
	ensureProject(path: string, hostId?: string): Promise<Project>;
	inspectBinding(
		request: CliManagedRunPresentationRequest,
		state: CliManagedRunPresentationState,
	): Promise<ManagedRunPresentationBinding>;
	resolveReference(panelId: string): Promise<{
		desktopId: string;
		panelId: string;
	}>;
	requestSpaceMount(spaceId: string): void;
	waitForSpace(spaceId: string): Promise<unknown | undefined>;
	openAgent(
		spaceId: string,
		agent: Agent,
		position?: PanelPosition,
		preferredPanelId?: string,
		admission?: WorkerColumnAdmission,
	): string | WorkerPaneUnplaced | false;
	waitForAttachment(identity: {
		desktopId: string;
		panelId: string;
		sessionId: string;
		workspaceId: string;
	}): Promise<unknown>;
}

/** A Host that missed the bounded probe, as on a busy machine. That says
 * nothing about its session, so the pane opens and its own bounded reconnect
 * waits for the Host (#4036). */
function hostOnlyMissedProbe(session: HmuxSessionSummary): boolean {
	return (
		session.health === "unprobed" ||
		(session.health === "stale_transport" && session.hostProcessAlive !== false)
	);
}

/** Refuse a local session that is known not to be the Run's, or known not to
 * be showable. The Run's receipt names the exact generation to bind. */
async function requireLocalManagedSession(request: ManagedRunProjectionInput) {
	const [result] = await inspectHmuxSessionsExact([
		{ sessionId: request.sessionId, workspaceId: request.workspaceId },
	]);
	if (result.outcome === "unprobed") return;
	const session = sessionFromExactHmuxInspection(result);
	if (!session) {
		failCliManagedRunPresentation(
			"managed_session_not_found",
			"managed Run session was not found",
		);
	}
	if (session.sessionClass !== "managed") {
		failCliManagedRunPresentation(
			"managed_session_identity_mismatch",
			"managed Run session is not a managed session",
		);
	}
	requireManagedRunPresentationGeneration(
		session.stopFence,
		request.generation,
	);
	if (session.lifecycle === "exited") {
		failCliManagedRunPresentation(
			"managed_session_exited",
			"managed Run session has already exited",
		);
	}
	if (session.lifecycle !== "ready" && !hostOnlyMissedProbe(session)) {
		failCliManagedRunPresentation(
			"managed_session_not_ready",
			`managed Run session is not ready (${session.health ?? session.lifecycle})`,
		);
	}
}

export async function inspectManagedRunPresentationBinding(
	request: ManagedRunProjectionInput,
	state: CliManagedRunPresentationState,
	resolveLaunchKey: typeof resolveManagedRunLaunchKey = resolveManagedRunLaunchKey,
): Promise<ManagedRunPresentationBinding> {
	if (request.source === "local") {
		await requireLocalManagedSession(request);
		const createIdempotencyKey = await resolveLaunchKey(request);
		return {
			...hmuxManagedBinding(
				request.sessionId,
				request.workspaceId,
				undefined,
				undefined,
				request.generation,
				request.backendProfileId,
			),
			createIdempotencyKey,
		};
	}
	const host = resolveBackendPresentationSshHost(
		request,
		state.sshHosts,
		failCliManagedRunPresentation,
	);
	const createIdempotencyKey = await resolveLaunchKey(request);
	const provisional = remoteHmuxManagedBinding(
		request.sessionId,
		request.workspaceId,
		host.id,
		`bridge_${request.agentId}`,
		createIdempotencyKey,
	);
	const { session } = await resolveRemoteHmuxStandaloneController(
		state.sshHosts,
		provisional,
	);
	if (session.providerId !== request.providerId) {
		failCliManagedRunPresentation(
			"managed_session_identity_mismatch",
			"remote managed Run provider identity changed",
		);
	}
	const generation = hmuxManagedGeneration(session);
	requireManagedRunPresentationGeneration(generation, request.generation);
	return remoteHmuxManagedBinding(
		request.sessionId,
		request.workspaceId,
		host.id,
		provisional.commandBridgeNonce,
		createIdempotencyKey,
		generation,
		undefined,
		undefined,
		request.backendProfileId,
	);
}

async function resolveProject(
	request: CliManagedRunPresentationRequest,
	state: CliManagedRunPresentationState,
	dependencies: CliManagedRunPresentationDependencies,
) {
	return resolveRunPresentationProject(
		state.projects,
		request.projectPath,
		presentationSshHostId(
			request,
			state.sshHosts,
			failCliManagedRunPresentation,
		),
		dependencies.ensureProject,
		failCliManagedRunPresentation,
	);
}

export const cliManagedRunPresentationDependencies: CliManagedRunPresentationDependencies = {
	claim: claimCliRequest,
	refreshRuntime: rereadRunOnConflict,
	windowLabel: () => getCurrentWebviewWindow().label,
	readState: () => useStore.getState(),
	setState: (project) => useStore.setState((state) => project(state)),
	ensureProject: ensureRunProject,
	inspectBinding: inspectManagedRunPresentationBinding,
	resolveReference: resolvePaneById,
	requestSpaceMount: requestDesktopPrewarm,
	waitForSpace: waitForDesktopDockview,
	openAgent: openRunAgentPanel,
	waitForAttachment: (identity) => {
		// An agent's pane attaches nothing while its Space rests.
		wakeRestingSpace(identity.desktopId);
		return waitForExactHmuxPaneAttachment(
			{
				...identity,
				windowLabel: getCurrentWebviewWindow().label,
			},
			({ ownerId, sessionId, workspaceId }) =>
				hmux.paneAttachmentStatus(ownerId, sessionId, workspaceId),
		);
	},
};

function errorPayload(error: unknown) {
	return {
		code:
			error &&
			typeof error === "object" &&
			"code" in error &&
			typeof error.code === "string"
				? error.code
				: "managed_run_presentation_failed",
		message: error instanceof Error ? error.message : String(error),
	};
}

function requireTargetSpaceWindow(
	request: CliManagedRunPresentationRequest,
	state: CliManagedRunPresentationState,
	windowLabel: string,
) {
	const targetSpace = state.spaces.find(
		(space) => space.id === request.spaceId,
	);
	if (!targetSpace) {
		failCliManagedRunPresentation(
			"client_space_not_found",
			`Space ${request.spaceId} was not found`,
		);
	}
	let accepted: boolean;
	try {
		accepted = spaceWindowAccepts(targetSpace, request.windowLabel);
	} catch {
		failCliManagedRunPresentation(
			"client_space_window_changed",
			`Space ${request.spaceId} no longer has a valid window address`,
		);
	}
	if (!accepted || windowLabel !== request.windowLabel) {
		failCliManagedRunPresentation(
			"client_space_window_changed",
			`Space ${request.spaceId} moved to another window before presentation`,
		);
	}
}

/** Prepare the presentation, then project the Agent and commit its pane once
 * the Run's turn among its lead's workers comes, unless the request asked for
 * a readable worker cell and its lead's column has none left. */
async function commitManagedRunPane(
	request: ManagedRunPanePresentationRequest,
	dependencies: CliManagedRunPresentationDependencies,
	initial: CliManagedRunPresentationState,
	turn: RunPresentationTurn,
): Promise<ManagedRunPaneCommit | ManagedRunUnplaced> {
	const binding = await dependencies.inspectBinding(
		request,
		dependencies.readState(),
	);
	dependencies.requestSpaceMount(request.spaceId);
	if (!(await dependencies.waitForSpace(request.spaceId))) {
		failCliManagedRunPresentation(
			"client_space_mount_timeout",
			`Space ${request.spaceId} did not publish its Dockview`,
		);
	}
	const project = await resolveProject(
		request,
		dependencies.readState(),
		dependencies,
	);
	const presentationWorktree =
		request.presentationWorktree ??
		snapshotAgentRunPresentationWorktree(
			request.worktree,
			initial.agents,
			project,
			request.providerId,
		);
	const position = request.panePosition;
	let preferredPanelId: string | undefined;
	if (!position && request.referencePanelId) {
		const reference = await dependencies.resolveReference(
			request.referencePanelId,
		);
		if (reference.desktopId !== request.spaceId) {
			failCliManagedRunPresentation(
				"client_source_pane_changed",
				"invoking pane moved to another Space before presentation",
			);
		}
		// Resolve the caller here, but choose an axis from the latest geometry
		// inside the synchronous pane commit, including consecutive spawns.
		preferredPanelId = reference.panelId;
	}
	await turn.wait();
	const projectRun = () =>
		projectManagedRunPresentationAgent(
			dependencies.readState(),
			{ ...request, presentationWorktree },
			project,
			binding,
		);
	await dependencies.refreshRuntime?.(request, projectRun);
	requireTargetSpaceWindow(
		request,
		dependencies.readState(),
		dependencies.windowLabel(),
	);
	const projected = projectRun();
	dependencies.setState(() => projected.patch);
	const opened = dependencies.openAgent(
		request.spaceId,
		projected.agent,
		position,
		preferredPanelId,
		request.workerColumnFloor ? "readable" : "always",
	);
	if (!opened) {
		failCliManagedRunPresentation(
			"client_space_changed",
			`Space ${request.spaceId} changed before pane commit`,
		);
	}
	if (typeof opened !== "string") {
		return {
			unplaced: opened.unplaced,
			agentId: projected.agent.id,
			sessionId: request.sessionId,
		};
	}
	return {
		spaceId: request.spaceId,
		desktopId: request.spaceId,
		panelId: opened,
		agentId: projected.agent.id,
		sessionId: request.sessionId,
		workspaceId: request.workspaceId,
		runtime: "hmux_managed_v1",
		outcome: projected.outcome,
	};
}

async function performManagedRunPresentation(
	request: ManagedRunPanePresentationRequest,
	dependencies: CliManagedRunPresentationDependencies,
	authorize: () => Promise<boolean>,
) {
	const initial = dependencies.readState();
	requireTargetSpaceWindow(request, initial, dependencies.windowLabel());
	if (!(await authorize())) return null;
	const turn = enterRunPresentationOrder(request);
	let pane: ManagedRunPaneCommit | ManagedRunUnplaced;
	try {
		pane = await commitManagedRunPane(request, dependencies, initial, turn);
	} finally {
		turn.leave();
	}
	if ("unplaced" in pane) {
		// The answer `agent.run-background` gives, with why there is no pane.
		return {
			ok: true,
			reason: pane.unplaced,
			agent: { agentId: pane.agentId, sessionId: pane.sessionId },
		};
	}
	try {
		await dependencies.waitForAttachment({
			desktopId: pane.desktopId,
			panelId: pane.panelId,
			sessionId: pane.sessionId,
			workspaceId: pane.workspaceId,
		});
	} catch (cause) {
		throw new ManagedRunPaneCommittedError(pane, cause);
	}
	return { ok: true, pane };
}

/** Present one already-created managed Run in this client. The backend Run is
 * authoritative; this transaction only projects it into IDE state and a pane. */
export async function presentManagedRun(
	params: ManagedRunPanePresentationRequest,
	dependencies: CliManagedRunPresentationDependencies = cliManagedRunPresentationDependencies,
) {
	const result = await performManagedRunPresentation(
		params,
		dependencies,
		async () => true,
	);
	if (!result) {
		failCliManagedRunPresentation(
			"client_presentation_not_authorized",
			"managed Run presentation was not authorized",
		);
	}
	return result;
}

export async function handleCliManagedRunPresentation(
	params: Record<string, unknown>,
	reqId: string,
	dependencies: CliManagedRunPresentationDependencies = cliManagedRunPresentationDependencies,
) {
	let request: CliManagedRunPresentationRequest;
	try {
		request = parseCliManagedRunPresentationRequest(params);
	} catch (error) {
		if (
			dependencies.windowLabel() !== "main" ||
			!(await dependencies.claim(reqId))
		)
			return null;
		return { ok: false, error: errorPayload(error) };
	}
	// cli:request may reach peer WebViews. Only the addressed window can
	// claim the request, including a refusal if the Space moved meanwhile.
	if (dependencies.windowLabel() !== request.windowLabel) return null;
	let claimed = false;
	const claim = async () => {
		if (claimed) return true;
		claimed = await dependencies.claim(reqId);
		return claimed;
	};
	try {
		return await performManagedRunPresentation(request, dependencies, claim);
	} catch (error) {
		if (!(await claim())) return null;
		if (error instanceof ManagedRunPaneCommittedError) {
			return { ok: true, pane: error.pane };
		}
		return { ok: false, error: errorPayload(error) };
	}
}
