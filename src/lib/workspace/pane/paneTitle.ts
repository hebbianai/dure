import { normalizeAgentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

export function cwdName(cwd?: string): string | undefined {
  const value = cwd?.trim();
  if (!value) return undefined;
  if (value === "/" || /^[A-Za-z]:[\\/]?$/.test(value)) return value;
  return value.replace(/[\\/]+$/, "").split(/[\\/]/).filter(Boolean).pop();
}

export function agentPaneTitle(
  agentName: string,
  ...directoryCandidates: Array<string | undefined>
): string {
  return directoryCandidates.map(cwdName).find(Boolean) ?? agentName;
}

export function terminalPaneTitle(hostLabel: string, cwd?: string): string {
  const directory = cwdName(cwd);
  return directory ? `${hostLabel} · ${directory}` : hostLabel;
}

/** A runtime title worth showing as a name: trimmed, non-empty, and not the
 * provider's opaque conversation identity leaking through as if it were one.
 * Both the pane header and the Spaces row decide through this, so a title
 * that one of them shows is never one the other hides. */
export function observedTitle(
  runtimeTitle: string | undefined,
  opaqueConversationId?: string,
): string | undefined {
  const observed = runtimeTitle?.trim();
  if (!observed || observed === opaqueConversationId?.trim()) return undefined;
  return observed;
}

/** Prefer a runtime's replaceable presentation title without exposing the
 * provider's opaque conversation identity as a human-facing pane name. */
export function paneTitleFromObservedTitle(
  runtimeTitle: string | undefined,
  fallback: string,
  opaqueConversationId?: string,
): string {
  return observedTitle(runtimeTitle, opaqueConversationId) ?? fallback;
}

export type TitledAgent = Pick<
  Agent,
  "name" | "displayName" | "runParent" | "nameSupplied" | "scheduleName"
>;

/** Older computers know only the generated Run slug and worktree. They
 * share the first twelve digits of the same digest (schedule_runtime.rs). */
export function scheduledRunDigest(agent: TitledAgent): string | undefined {
  if (agent.nameSupplied || agent.runParent) return undefined;
  return /^scheduled-([0-9a-f]{12})$/.exec(agent.name)?.[1];
}

function readableTitle(agent: TitledAgent, title: string): string {
  const digest = scheduledRunDigest(agent);
  if (!digest) return title;
  const folder = /^automation-([0-9a-f]{64})$/.exec(title)?.[1];
  return title === agent.name || folder?.startsWith(digest)
    ? t("automations.runTitle", { id: digest.slice(0, 8) })
    : title;
}

/** The title an Agent carries whatever its runtime reports: a name the user
 * chose, the name its Run was given (`dure run --name lead-auth`), or a
 * worker's Run name (`work-555`). A worker is a Run started from another
 * Agent's Session; a lead's workers share one provider, so their terminal
 * titles do not say which is which, even when Dure made their names up.
 * Where this title stands, the provider's title is secondary. */
export function chosenAgentTitle(agent: TitledAgent): string | undefined {
  return (
    normalizeAgentDisplayName(agent.name, agent.displayName) ??
    (agent.nameSupplied || agent.runParent ? agent.name : undefined)
  );
}

/** A schedule describes this occurrence. Unlike a chosen name it must not
 * move to another agent when the conversation is continued. */
function runTitle(agent: TitledAgent): string | undefined {
  return chosenAgentTitle(agent) ?? agent.scheduleName;
}

/** One authority for the Agent title rendered by Dockview, PaneChrome, and
 * Spaces. The chosen title wins; replaceable provider evidence follows;
 * directory identity is the stable fallback. */
export function resolveAgentPaneTitle({
  agent,
  runtimeTitle,
  opaqueConversationId,
  directoryCandidates = [],
}: {
  agent: TitledAgent;
  runtimeTitle?: string;
  opaqueConversationId?: string;
  directoryCandidates?: readonly (string | undefined)[];
}): string {
  return (
    runTitle(agent) ??
    readableTitle(
      agent,
      paneTitleFromObservedTitle(
        runtimeTitle,
        agentPaneTitle(agent.name, ...directoryCandidates),
        opaqueConversationId,
      ),
    )
  );
}

/** A saved pane's title where no view is mounted to observe its runtime,
 * such as a pane in a Space that is not open. The titles a mounted view
 * shows whatever the runtime reports stand first: a person's title for the
 * pane, then an Agent pane's chosen title. Then comes the title the pane's
 * view last saved, which can predate the Agent's facts (a Run's name read
 * after its pane was last open). */
export function savedPaneTitle({
  paneTitle,
  agent,
  savedTitle,
}: {
  paneTitle?: string;
  agent?: TitledAgent;
  savedTitle?: string;
}): string | undefined {
  return paneTitle ?? (agent && runTitle(agent)) ??
    (agent && savedTitle ? readableTitle(agent, savedTitle) : savedTitle);
}

/** Keep the effective title in diagnostics without repeating it when the
 * metadata description already begins with that same title. */
export function paneTitleTooltip(title: string, detail: string): string {
  return detail === title || detail.startsWith(`${title} ·`)
    ? detail
    : `${title} — ${detail}`;
}
