import { trimTrailingSlash } from "@/lib/files/paths";
import { isHmuxProviderSessionSourceIdentity } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import { t } from "@/lib/i18n";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { waitsForPerson } from "@/lib/agents/needsPerson";
import { supportsStandaloneManagedPromotion } from "@/lib/sessions/managed/managedProviderCapabilities";
import type { Project, Provider } from "@/types";

export type HmuxManagedPromotionAvailability =
  | "hidden"
  | "eligible"
  | "working"
  | "attention_required"
  | "not_ready"
  | "project_not_found"
  | "project_ambiguous";

export interface HmuxManagedPromotionCandidate {
  readonly kind: string;
  readonly hostId?: string;
  readonly runtime?: string;
  readonly workspaceId?: string;
  readonly provider?: Provider | null;
  readonly displayState?: AgentDisplayState;
  /** The Host says the provider works (its `activity`): a turn runs, or work
   * a turn left runs or is scheduled (a shell, a subagent, a timed prompt).
   * The display state reads the latter as waiting, and converting would stop
   * that work with the provider. */
  readonly busy?: boolean;
  readonly cwd?: string;
}

function ownsCwd(projectPath: string, cwd: string): boolean {
  const root = trimTrailingSlash(projectPath);
  const target = trimTrailingSlash(cwd);
  return target === root || target.startsWith(`${root}/`);
}

/**
 * Cheap, read-only Spaces/PaneChrome hint. The conversion inspection remains
 * authoritative and repeats every identity/cwd/process fence before mutation.
 * The provider comes from the Host's inspection of the pane's local process
 * tree or from a local provider hook, so a pane whose shell runs `ssh` to
 * another machine reports no provider and stays hidden.
 */
export function hmuxManagedPromotionAvailability(
  candidate: HmuxManagedPromotionCandidate,
  projects: readonly Project[],
): HmuxManagedPromotionAvailability {
  if (
    candidate.kind !== "term" ||
    candidate.hostId ||
    !isHmuxProviderSessionSourceIdentity({
      kind: candidate.kind,
      runtime: candidate.runtime,
      source: "local",
      workspaceId: candidate.workspaceId,
    }) ||
    !candidate.provider ||
    // A provider without a reviewed exact-resume adapter never converts, so
    // its pane offers nothing rather than a control that stays disabled.
    !supportsStandaloneManagedPromotion(candidate.provider)
  ) {
    return "hidden";
  }
  if (candidate.busy || candidate.displayState === "working") return "working";
  // Converting stops the provider, so a question, an approval, a sign-in,
  // a terminal dialog or an error it waits on would be lost with it.
  if (waitsForPerson(candidate.displayState)) return "attention_required";
  if (
    candidate.displayState === undefined ||
    candidate.displayState === "connecting" ||
    candidate.displayState === "exited"
  ) {
    return "not_ready";
  }

  const cwd = candidate.cwd?.trim();
  if (!cwd) return "project_not_found";
  const matches = projects
    .filter(
      (project) =>
        project.kind === "local" && ownsCwd(project.path, cwd),
    )
    .sort(
      (left, right) =>
        trimTrailingSlash(right.path).length - trimTrailingSlash(left.path).length,
    );
  const mostSpecific = matches[0];
  if (!mostSpecific) return "project_not_found";
  const specificity = trimTrailingSlash(mostSpecific.path).length;
  return matches.filter(
    (project) => trimTrailingSlash(project.path).length === specificity,
  ).length === 1
    ? "eligible"
    : "project_ambiguous";
}

export function hmuxManagedPromotionLabel(
  availability: HmuxManagedPromotionAvailability,
): string {
  switch (availability) {
    case "eligible":
      return t("common.switchToManagedSession");
    case "working":
      return t("hmux.conversion.eligibility.agentWorking");
    case "attention_required":
      return t("hmux.conversion.eligibility.attentionRequired");
    case "not_ready":
      return t("hmux.conversion.eligibility.notReady");
    case "project_not_found":
      return t("hmux.conversion.eligibility.projectNotFound");
    case "project_ambiguous":
      return t("hmux.conversion.eligibility.projectAmbiguous");
    case "hidden":
      return "";
  }
}
