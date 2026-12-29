import {
	EXPLICIT_RUNTIME_INSPECTION_LIMIT,
	observeRuntimeChange,
} from "@/lib/agents/agentRuntimeConvergence";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import { withLaunchPicksHeld } from "@/lib/agents/agentLaunchHolds";
import { agentRuntimeWorkspaceRepairMatches } from "@/lib/agents/agentRuntimeReplacementTarget";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { observeAgentRuntimeAction } from "@/lib/agents/agentRuntimeActionObservation";
import { transitionAgentRuntime } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	type AgentProjectMovePlan,
	createAgentProjectMoveClient,
} from "@/lib/ipc/dureAgentProjectMove";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { sameDureBackendRouteTarget } from "@/lib/ipc/dureBackendRoute";
import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import { t } from "@/lib/i18n";
import type { PreparedAgentProjectMove } from "./agentProjectMoveTypes";
import { convergeManagedAgentRehost } from "@/lib/sessions/managed/managedAgentRehostConvergence";
import { useStore } from "@/store";
import { agentProjectMoveChange } from "../../../cli/lib/contracts/agent-project-move.mjs";

/** A local refusal, known not to have submitted the reviewed operation. */
class AgentProjectMoveRefusal extends Error {
	readonly submitted = false;
	constructor(
		readonly code: string,
		readonly details?: Record<string, unknown>,
	) {
		super(code);
	}
}

/** The backend journal owns recovery. A dialog keeps only its reviewed request. */
export async function prepareAgentProjectMove(
	agentId: string,
): Promise<PreparedAgentProjectMove> {
	const rehost = convergeManagedAgentRehost(agentId, `agent:${agentId}`);
	await rehost.catch(() => null);
	let conversation: string | null | undefined;
	const {
		client: runtime,
		observation: source,
		checkpoint,
		projectionContext,
	} = await observeAgentRuntimeAction(
		agentId,
		(value) => {
			if (conversation !== undefined && value !== conversation)
				throw new AgentProjectMoveRefusal(
					"client_project_move_preview_stale",
				);
			conversation = value;
		},
		rehost,
	);
	const pending =
		source.state === "repair_required" || source.state === "transitioning"
			? await runtime.inspectTransitionIntent(source)
			: undefined;
	const recoveredPlan = pending?.workspaceMovePlan;
	const sourceRevision =
		source.state === "stable"
			? source.selectionRevision
			: source.state === "closed" && source.stage === "stopped"
				? source.source?.selectionRevision
				: recoveredPlan?.source.revision;
	if (sourceRevision === undefined)
		throw new AgentProjectMoveRefusal(
			"client_project_move_source_unavailable",
		);
	const assertInputPreserved = () => {
		const current = useStore
			.getState()
			.agents.find((candidate) => candidate.id === agentId);
		if (!current || current.pendingCmd || agentChangeWaits(current))
			throw new AgentProjectMoveRefusal(
				"client_project_move_pending_input",
			);
	};
	const preDispatch = () => {
		try {
			checkpoint();
			assertInputPreserved();
		} catch (error) {
			throw error instanceof AgentProjectMoveRefusal
				? error
				: new AgentProjectMoveRefusal(
						"client_project_move_preview_stale",
					);
		}
	};
	const authority = source.routeAuthority;
	const client = createAgentProjectMoveClient({
		profileId: source.backendProfileId,
	});
	// Recovery does not depend on a projects-list request or the user's current selection.
	const listed = recoveredPlan
		? { projects: [], complete: true }
		: await client.projects(authority);
	// The agent's own project is no destination: the backend refuses it
	// (`agent_project_move_already_in_project`, #2662).
	const here = projectionContext?.workspace.projectId;
	const projects = listed.projects.filter((project) => project.id !== here);
	const { complete } = listed;
	let attempted = !!recoveredPlan;
	/** What became of the plan's move, as the CLI reads it (#2662). A repair
	 * back into the source folder also ends it. A fresh reader may observe a
	 * new generation, but cannot retarget this owner. */
	const check = async (plan: AgentProjectMovePlan) => {
		const readAuthority = await resolveSelectedDureBackendRouteAuthority(
			source.backendProfileId,
		);
		if (
			readAuthority.profileId !== authority.profileId ||
			readAuthority.backend.id !== authority.backend.id ||
			!sameDureBackendRouteTarget(readAuthority.target, authority.target)
		)
			throw new Error("client_project_move_backend_changed");
		const read = await createDureAgentRuntimeClient({
			profileId: source.backendProfileId,
		}).inspectChange(agentId, readAuthority, agentProjectMoveChange(plan));
		const { observed } = read;
		if (
			observed.state !== "stable" ||
			(read.outcome !== "completed" &&
				!agentRuntimeWorkspaceRepairMatches(plan, observed))
		)
			return read;
		projectAgentRuntimeTransition(agentId, observed);
		return { ...read, outcome: "completed" as const };
	};
	const state = useStore.getState();
	const currentProjectName =
		listed.projects.find((project) => project.id === here)?.displayName ??
		state.projects?.find((project) => project.id === here)?.name ??
		here;
	const currentAgent = state.agents?.find(
		(candidate) => candidate.id === agentId,
	);
	const currentAccountLabel = currentAgent?.accountId
		? (state.accounts?.find((a) => a.id === currentAgent.accountId)?.name ??
			currentAgent.accountId)
		: t("common.systemDefault");
	const move: PreparedAgentProjectMove = {
		agentId,
		backendProfileId: source.backendProfileId,
		agentName: currentAgent?.name ?? agentId,
		currentProjectName,
		currentAccountLabel,
		projects,
		complete,
		recoveredPlan,
		recoveredStatus: pending?.state,
		async preview(
			projectId: string,
			projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
		) {
			preDispatch();
			const plan = await (projectAccountsOverride
				? client.preview(agentId, projectId, authority, projectAccountsOverride)
				: client.preview(agentId, projectId, authority));
			if (
				plan.source.revision !== sourceRevision ||
				(conversation != null && plan.providerConversationRef !== conversation)
			)
				throw new AgentProjectMoveRefusal(
					"client_project_move_preview_stale",
				);
			return plan;
		},
		status: async (plan: AgentProjectMovePlan) => (await check(plan)).outcome,
		async repair(plan: AgentProjectMovePlan) {
			preDispatch();
			const { outcome, observed } = await check(plan);
			if (outcome !== "repair_required")
				throw new Error("client_project_move_unconfirmed");
			// Reuse runtime repair/reconciliation, including a lost repair response.
			// Its beforeTransition check runs after all awaited repair preparation.
			preDispatch();
			await transitionAgentRuntime({
				agentId,
				targetInteractionProfile: plan.targetInteractionProfile,
				expectedSourceRevision: plan.source.revision,
				expectedConversationId: plan.providerConversationRef,
				expectedOperationId: plan.operationId,
				expectedRouteAuthority: observed.routeAuthority,
				beforeTransition: preDispatch,
			});
		},
		async apply(
			plan: AgentProjectMovePlan,
			projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
		) {
			preDispatch();
			let mutationAuthority = authority;
			if (attempted) {
				const { outcome, observed } = await check(plan);
				if (outcome === "completed") return;
				// Only an exact admitted journal can authorize resuming this request
				// on a refreshed route. Unknown outcomes never mint another operation.
				if (
					observed.state !== "transitioning" ||
					observed.stage !== "admitted" ||
					observed.operationId !== plan.operationId
				)
					throw new Error("client_project_move_unconfirmed");
				mutationAuthority = observed.routeAuthority;
				preDispatch();
			}
			attempted = true;
			try {
				await (projectAccountsOverride
					? client.apply(plan, mutationAuthority, projectAccountsOverride)
					: client.apply(plan, mutationAuthority));
			} catch (error) {
				// What became of the move, by the classifier `dure runs move`
				// reads it with: done, or refused with the runtime still as it
				// was, which started nothing (#2662). `check` makes each read on
				// the route it resolves, with the move's own change.
				await observeRuntimeChange(
					{ inspectChange: () => check(plan) },
					{ agentId, routeAuthority: authority },
					agentProjectMoveChange(plan),
					error,
					EXPLICIT_RUNTIME_INSPECTION_LIMIT,
				);
				return;
			}
			if ((await check(plan)).outcome !== "completed")
				throw new Error("client_project_move_unconfirmed");
		},
	};
	// Meanwhile no surface takes a pick of launch settings (#4171).
	const held = (run: () => Promise<void>) =>
		withLaunchPicksHeld(source.backendProfileId, agentId, run);
	return {
		...move,
		repair: (plan) => held(() => move.repair(plan)),
		apply: (plan, override) => held(() => move.apply(plan, override)),
	};
}
