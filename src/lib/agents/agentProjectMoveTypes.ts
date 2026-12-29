import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import type { AgentProjectMovePlan } from "../../../cli/lib/contracts/agent-project-move.mjs";
import type { AgentRuntimeChangeOutcome as AgentProjectMoveStatus } from "../../../cli/lib/contracts/agent-runtime.mjs";

export type { AgentProjectMoveStatus };

/** One prepared move: the destinations it offers, a plan the backend journal
 * recovered, and the steps that act on a reviewed plan. */
export interface PreparedAgentProjectMove {
	readonly agentId?: string;
	readonly backendProfileId?: string;
	readonly agentName?: string;
	readonly currentProjectName?: string;
	readonly currentAccountLabel?: string;
	readonly projects: readonly {
		readonly id: string;
		readonly displayName: string;
	}[];
	readonly complete: boolean;
	readonly recoveredPlan?: AgentProjectMovePlan;
	readonly recoveredStatus?: "repair_required" | "transitioning";
	preview(
		projectId: string,
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
	): Promise<AgentProjectMovePlan>;
	status(plan: AgentProjectMovePlan): Promise<AgentProjectMoveStatus>;
	repair(plan: AgentProjectMovePlan): Promise<void>;
	apply(
		plan: AgentProjectMovePlan,
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
	): Promise<void>;
}

/** Where one Agent's project move runs. The pane prepares it in its own window
 * (`localAgentProjectMovePort`); the Agent's large window sends every step to
 * the window that owns the source pane (#624). The move dialog is the same on
 * both surfaces. */
export interface AgentProjectMovePort {
	prepare(): Promise<PreparedAgentProjectMove>;
}
