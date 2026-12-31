// Pure logic for the one-time macOS Local Network notice and the Settings
// Local network request button (#4060 Slice 3).
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { MacosLocalNetworkRequestResult } from "@/lib/ipc/macosLocalNetwork";
import {
	terminalPaneHostId,
	terminalPaneReferencedHostIds,
} from "@/lib/terminal/paneHostIdentity";
import { sessionKindExecutionProfile } from "@/lib/terminal/sessionKindExecutionProfile";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import type { Agent, Project } from "@/types";

export type LocalNetworkAgentSample = Pick<
	Agent,
	"projectId" | "runtimeBinding" | "interactionProfile"
> &
	Partial<Pick<Agent, "sessionKind">>;

type LocalNetworkProjectSample = Pick<Project, "id" | "kind">;

function isLocalTerminalPanel(
	component: string | undefined,
	params: Record<string, unknown>,
): boolean {
	if (component !== "terminal") return false;
	if (
		terminalPaneHostId(params) !== undefined ||
		terminalPaneReferencedHostIds(params).length > 0
	) {
		return false;
	}
	return true;
}

function isLocalAgent(
	agent: LocalNetworkAgentSample,
	remoteProjects: ReadonlySet<string>,
): boolean {
	if (
		agent.sessionKind !== undefined &&
		sessionKindExecutionProfile(agent.sessionKind)?.transport !== "local"
	) {
		return false;
	}
	if (remoteProjects.has(agent.projectId)) return false;
	if (agent.runtimeBinding?.source === "ssh") return false;
	return agentBackendProfileId(agent) === "local";
}

/** Whether the person has at least one agent or terminal on this computer (not
 * only SSH agents or SSH terminals). The one-time macOS Local Network notice
 * appears only when they do (#4060). */
export function hasLocalAgentOrTerminal(
	agents: readonly LocalNetworkAgentSample[],
	layouts: Readonly<Record<string, unknown>>,
	projects: readonly LocalNetworkProjectSample[] = [],
): boolean {
	const remoteProjects = new Set(
		projects
			.filter((project) => project.kind === "ssh")
			.map((project) => project.id),
	);
	if (agents.some((agent) => isLocalAgent(agent, remoteProjects))) {
		return true;
	}
	for (const layout of Object.values(layouts)) {
		for (const panel of panelsFromLayout(layout)) {
			if (isLocalTerminalPanel(panel.component, panel.params)) {
				return true;
			}
		}
	}
	return false;
}

type SettingsLocalNetworkOutcome = "starter" | "app_fallback";

/** Triggers a macOS Local Network prompt from Settings: asks the local backend
 * when it runs under Dure's session starter, and falls back to the desktop
 * app's own `request_privacy_prompt("local_network")` otherwise. */
export async function requestSettingsLocalNetwork(deps: {
	readonly requestViaBackend: () => Promise<MacosLocalNetworkRequestResult>;
	readonly requestViaApp: () => Promise<void>;
	readonly onStarterRequested?: () => void;
}): Promise<SettingsLocalNetworkOutcome> {
	try {
		const outcome = await deps.requestViaBackend();
		if (outcome.underStarter) {
			deps.onStarterRequested?.();
			return "starter";
		}
	} catch {
		// Older or unreachable local backend: fall back to the app's own prompt.
	}
	await deps.requestViaApp();
	return "app_fallback";
}
