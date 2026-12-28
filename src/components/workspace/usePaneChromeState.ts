// PaneChrome's designated store-wiring point (cluster wiring hook). Every
// global-store subscription the pane header needs lives here; the component
// consumes the returned values and keeps rendering only. Each selector stays
// its own useStore subscription so rerender semantics match the previous
// inline wiring exactly.
import { useRunningConversationPeers } from "@/components/sessions/useRunningConversationPeers";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { runningProvider } from "@/lib/sessions/runtime/runningProvider";
import {
	getHmuxPaneHealth,
	useHmuxPaneHealthPresentation,
} from "@/lib/terminal/hmuxPaneHealthStore";
import {
	isHmuxPaneBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import {
	type AgentPaneParameters,
	agentIdFromPane,
} from "@/lib/workspace/layout/agentPaneParameters";
import { terminalPaneHostId } from "@/lib/terminal/paneHostIdentity";
import { pinKeyOfPane } from "@/lib/agents/agentPin";
import type { LocalHmuxPaneParameters } from "@/lib/workspace/pane/paneHmuxRehostAction";
import { popoutReturnTargetSpace } from "@/lib/workspace/window/popout";
import { useStore } from "@/store";
import type { Agent, Space } from "@/types";

const CLOSED_PANE_MENU_AGENTS: readonly Agent[] = [];
const CLOSED_PANE_MENU_SPACES: readonly Space[] = [];

export interface PaneParams extends LocalHmuxPaneParameters {
	agentRef?: AgentPaneParameters["agentRef"];
	agentId?: string;
	sessionId?: string;
	hostId?: string;
	cwd?: string;
	binding?: TerminalPaneBindingV1;
}

export function usePaneChromeState({
	params,
	panelId,
	component,
	desktopId,
	paneRuntimeId,
	includeSwitchCandidates,
	includePopoutReturnTarget = false,
}: {
	params: PaneParams | undefined;
	panelId: string;
	component: string;
	desktopId: string | undefined;
	paneRuntimeId: string;
	includeSwitchCandidates: boolean;
	includePopoutReturnTarget?: boolean;
}) {
	const agentId = agentIdFromPane({ id: panelId, component, params });
	const agent = useStore((s) => s.agents.find((a) => a.id === agentId));
	const candidatePaneBinding = params?.binding;
	const paneBinding = isHmuxPaneBinding(candidatePaneBinding)
		? candidatePaneBinding
		: undefined;
	const candidateAgentBinding = agent?.runtimeBinding;
	const agentBinding = isHmuxPaneBinding(candidateAgentBinding)
		? candidateAgentBinding
		: undefined;
	const isAgentPane = component === "agent";
	const hmuxBinding = isAgentPane ? agentBinding : paneBinding;
	// Only a terminal pane shows a session. Other panes (e.g. a standalone Diff)
	// may keep a sessionId as provenance, which must not retitle them.
	const isTerminalPane = component === "terminal";
	const sessionId =
		hmuxBinding?.sessionId ?? (isTerminalPane ? params?.sessionId : undefined);
	// 파일 뷰어 pane(이미지·영상 포함)도 숨길 수 있다 — 세션이 없으므로 파일
	// 좌표를 기록해 두고 복원 시 다시 연다(hiddenFilePanesStore).
	const projects = useStore((s) => s.projects);
	const sshHosts = useStore((s) => s.sshHosts);
	const spaces = useStore((s) =>
		includeSwitchCandidates ? s.spaces : CLOSED_PANE_MENU_SPACES,
	);
	const desktopKind = useStore((s) =>
		desktopId
			? s.spaces.find((desktop) => desktop.id === desktopId)?.kind
			: undefined,
	);
	const popoutReturnSpaceName = useStore((s) =>
		desktopId && includePopoutReturnTarget
			? popoutReturnTargetSpace(s.spaces, desktopId)?.name
			: undefined,
	);
	const project = projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	const liveCwd = useStore((s) =>
		sessionId ? s.sessionCwd[sessionId] : undefined,
	);
	const terminalTitle = useStore((s) =>
		sessionId ? s.sessionTitle[sessionId] : undefined,
	);
	const sessionProvider = useStore((s) =>
		sessionId ? runningProvider(sessionId, s) : null,
	);
	const sessionAgentRuntimeState = useStore((s) =>
		sessionId ? s.sessionAgentRuntimeState[sessionId] : undefined,
	);
	const agentLiveCwd = useStore((s) =>
		agent ? s.sessionCwd[agent.sessionId] : undefined,
	);
	// The Host that owns the pane, by the rule every pane consumer shares: a
	// remote binding names it; the top-level id only survives for pre-binding
	// SSH layouts. Without this a remote standalone shell under a `term:` key
	// has no host here and reads as local.
	const paneHostId = params
		? terminalPaneHostId(params as Readonly<Record<string, unknown>>)
		: undefined;
	const sshHost = useStore((s) =>
		s.sshHosts.find((host) => host.id === paneHostId),
	);
	const agentSshHost = useStore((s) =>
		s.sshHosts.find((host) => host.id === project?.sshHostId),
	);
	const hmuxSessionMetadata = useStore((s) =>
		hmuxBinding
			? s.hmuxSessionMetadata[
					hmuxSessionMetadataKey(hmuxBinding.workspaceId, hmuxBinding.sessionId)
				]
			: undefined,
	);
	const hmuxHealth = useHmuxPaneHealthPresentation(paneRuntimeId);
	const agentExited = useStore((s) =>
		agent ? s.agentActivity[agent.id] === "exited" : false,
	);
	const getHmuxHealthSnapshot = () => getHmuxPaneHealth(paneRuntimeId);
	// The pin of a pane that shows an agent is the agent's (agentPin).
	const pinKey = pinKeyOfPane(desktopId, panelId, agent);
	const pinned = useStore((s) => s.pinnedPanes[pinKey] === true);
	const togglePanePin = useStore((s) => s.togglePanePin);
	const allAgents = useStore((s) =>
		includeSwitchCandidates ? s.agents : CLOSED_PANE_MENU_AGENTS,
	);
	const conversationPeers = useRunningConversationPeers(
		includeSwitchCandidates ? agent : undefined,
	);
	return {
		spaces,
		agent,
		sessionId,
		hmuxBinding,
		paneHostId,
		projects,
		sshHosts,
		desktopKind,
		popoutReturnSpaceName,
		project,
		liveCwd,
		terminalTitle,
		sessionProvider,
		sessionAgentRuntimeState,
		agentLiveCwd,
		sshHost,
		agentSshHost,
		hmuxSessionMetadata,
		hmuxHealth,
		agentExited,
		getHmuxHealthSnapshot,
		pinKey,
		pinned,
		togglePanePin,
		allAgents,
		conversationPeers,
	};
}
