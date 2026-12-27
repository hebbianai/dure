import type * as React from "react";
import { FileDiff, GitBranch } from "lucide-react";
import type { AgentToolbarGroupPresentation } from "@/components/agents/useAgentToolbarControls";
import { useProjectRepository } from "@/components/agents/useProjectRepository";
import { useGitAvailability } from "@/components/scm/useGitAvailability";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import {
  openAgentDiffWindow,
  openSourceControlWindow,
} from "@/lib/workspace/window/windows";
import type { Agent, Project } from "@/types";

interface AgentPanelWindowActionsProps {
  agent: Agent;
  project: Project | undefined;
  /** Interface-mode / hidden-control gating resolved by the caller. */
  presentation?: AgentToolbarGroupPresentation<
    "diff-window" | "source-control-window"
  >;
}

/** Secondary-window launchers shared by the agent panel toolbar. */
export function AgentPanelWindowActions({
  agent,
  project,
  presentation,
}: AgentPanelWindowActionsProps) {
  const slot = (
    id: "diff-window" | "source-control-window",
    node: React.ReactElement,
  ) =>
    presentation === undefined
      ? node
      : presentation.hidden.has(id)
        ? null
        : presentation.slot(id, node);
  // Opening the pane looks at a folder on this computer once, so one that
  // became a repository since it was registered gains the launchers, and one
  // that stopped being one loses them; the project keeps the answer.
  useProjectRepository(project ?? null);
  const repositoryUsable = project?.isRepo ?? false;
  const git = useGitAvailability(
    project?.kind === "ssh" ? (project.sshHostId ?? "") : null,
    Boolean(project) && repositoryUsable,
  );
  if (!project || !repositoryUsable || git.state.status !== "available") return null;

  return (
    <div
      className="flex shrink-0 items-center gap-0.5"
      data-agent-panel-window-actions
    >
      {slot(
        "diff-window",
        <ToolbarControl
          label={t("panels.agent.window.openDiff")}
          data-agent-pane-status="diff"
          icon={<FileDiff className="size-3.5 shrink-0" />}
          onClick={() => void openAgentDiffWindow(agent.id, agentDisplayName(agent))}
        />,
      )}
      {slot(
        "source-control-window",
        <ToolbarControl
          label={t("panels.agent.window.openSourceControl")}
          data-agent-pane-status="branch"
          icon={<GitBranch className="size-3.5 shrink-0" />}
          onClick={() => void openSourceControlWindow()}
        />,
      )}
    </div>
  );
}
