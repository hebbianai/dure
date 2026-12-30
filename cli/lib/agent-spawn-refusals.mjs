import { allFullUntil, providerCheckIncomplete } from "./contracts/launch-provider.mjs";
import { limitResetTime } from "./usage-pace.mjs";
import { terminalIntegrationGuidance } from "./provider-runtime-integration.mjs";
import { accountRefusal } from "./spawn-credential-refusal.mjs";
import { GIT_FOR_WINDOWS_MISSING } from "./backend-transport-error.mjs";
import { cloudStep, taskLimit } from "./cloud-steps.mjs";
import { projectRootRefusal } from "./project-root-refusal.mjs";

export const PROVIDER_PREFLIGHT_GUIDANCE = Object.freeze({
  provider_executable_unavailable:
    "The provider executable could not be resolved on the execution host. Install the selected provider there or fix the backend's PATH, then retry this request.",
  permission_mode_unsupported:
    "The selected provider does not support the requested permission mode. Choose another permission mode, then retry this request.",
  model_selection_unsupported:
    "The selected provider does not accept a model selection for this launch. Remove the model selection " +
    "(dure provider-defaults get shows saved defaults), then retry this request.",
  effort_selection_unsupported:
    "The selected provider does not accept an effort selection for this launch. Remove the effort selection " +
    "(dure provider-defaults get shows saved defaults), then retry this request.",
});

// Backends report the refused check as details.reasonCode since 0.2.58.
const PROVIDER_PREFLIGHT_UNNAMED =
  "The execution host refused the provider preflight but did not name the failed check. " +
  "Dure backends before 0.2.58 do not report it. Update Dure on that host, " +
  "then retry this request to see which check failed and how to fix it.";

/** A backend failure's detail with the reviewed guidance for this request. */
export function spawnFailureDetail(detail, request, profile, { explicitAccount = false } = {}) {
  if (providerCheckIncomplete(detail.remoteCode)) {
    detail.message = "Dure couldn't finish checking accounts. Try again, or choose an agent and account with --provider and --account.";
  }
  if (detail.remoteCode === "agent_spawn_no_provider_room") {
    const reasons = {
      unknown: "usage unavailable", paid: "paid by use", unconfirmed: "couldn’t confirm login",
      not_installed: "not installed", signed_out: "signed out", unsupported: "unsupported settings",
      first_setup_open: "first setup isn't finished", not_allowed: "not allowed for automatic starts",
    };
    const now = Date.now();
    const reset = allFullUntil(detail, now);
    const rows = (detail.logins ?? []).map(({ providerId, executionProfile, accountName, reason, limit }) => {
      const account = accountName || executionProfile.reference_id || "default account";
      const why = reason === "limit" ? limit?.resetsAtMs > now ? `full until ${limitResetTime(limit.resetsAtMs)}` : "full"
        : Object.hasOwn(reasons, reason) ? reasons[reason] : "unavailable";
      return `${providerId} (${account}) — ${why}`;
    });
    for (const { providerId, reason } of detail.services ?? []) {
      const why = reason === "not_listed" ? "not listed for this kind of work"
        : reason === "unconfirmed" ? "couldn’t confirm sign-in" : "not available";
      rows.push(`${providerId} — ${why}`);
    }
    const byKind = detail.services !== undefined || request?.workLevel !== undefined;
    const heading = byKind
      ? reset ? `No account has room until ${limitResetTime(reset)}, so nothing started.`
        : "No account is known to have room, so nothing started. Change the kind or choose a provider and account manually."
      : reset ? `No account has room until ${limitResetTime(reset)}, so Auto started nothing.`
        : "No account is known to have room, so Auto started nothing. Choose a provider and account.";
    detail.message = [heading, ...rows].join("\n");
    detail.disposition = "terminal";
  }
  if (detail.remoteCode === "cloud_cli_missing" || detail.remoteCode === "cloud_cli_old") {
    const action = detail.remoteCode === "cloud_cli_missing" ? "Install" : "Update to";
    detail.message = `${action} Codex CLI 0.179.0 or later on the execution host to run on Codex Cloud.`;
  }
  if (detail.remoteCode === "cloud_task_limit") {
    detail.message = taskLimit(detail.alternative);
  }
  const step = cloudStep(detail.remoteCode, request?.executionProfile);
  if (step) detail.message = `${step}\nNothing was started. After the step, run the command again.`;
  if (detail.remoteCode === "agent_spawn_project_not_found") {
    // Older backends classified every string error as retry_same. A missing
    // registration requires an explicit catalog or selector change first.
    detail.disposition = "terminal";
    detail.message =
      "No registered project matches this selector on the selected backend. Check dure projects list. " +
      "For an unregistered directory, run dure projects register <project-id> --path <absolute-path> explicitly, " +
      "then retry with the same idempotency key. Keep the same --backend selection for every command. " +
      "--path selects a containing registered project; it does not register one.";
  }
  Object.assign(
    detail,
    projectRootRefusal(detail.remoteCode, detail.otherAccount),
    accountRefusal(detail.remoteCode, detail.message, {
      accountId: detail.accountId ?? (
        explicitAccount && request?.executionProfile?.kind === "credential_reference"
          ? request.executionProfile.reference_id
          : undefined
      ),
      providerId: request?.providerId,
      backendId: profile?.id,
      alternative: detail.alternative,
    }),
  );
  if (detail.remoteCode === "agent_spawn_setup_git_for_windows_missing") {
    detail.message = `${GIT_FOR_WINDOWS_MISSING} Nothing was started.`;
  }
  if (detail.remoteCode === "agent_spawn_worktree_branch_exists") {
    detail.disposition = "terminal";
    detail.message =
      "The branch already exists in this project, so nothing was started. A Run's worktree starts a new branch: " +
      "pass --branch with a name that does not exist yet, or choose another --worktree name (its branch defaults to agent/<name>).";
  }
  // Only typed executable-resolution evidence carries setup advice. Arbitrary
  // backend text stays private and an unknown lookup never implies absence.
  if (detail.remoteCode === "agent_spawn_provider_unavailable") {
    const guidance = {
      provider_executable_not_found: "Provider executable not found on the execution host. Install the selected provider there or fix PATH, then retry this request.",
      provider_executable_not_executable: "The provider executable cannot run. Check its path and execute permissions on the execution host, then retry this request.",
      provider_executable_lookup_failed: "Dure could not inspect the provider executable on the execution host. Check path and access permissions, then retry this request.",
      provider_executable_path_missing: "PATH is unavailable on the execution host. Restore PATH, then retry this request.",
    }[detail.reasonCode];
    if (typeof guidance === "string") detail.message = guidance;
  }
  // A refused provider plan names its check with a typed failure code. Codes
  // without reviewed advice are still named rather than reported bare.
  if (detail.remoteCode === "agent_spawn_provider_preflight_failed") {
    if (typeof detail.reasonCode !== "string") {
      // Every current refusal carries the check; only an older backend omits it.
      detail.message = PROVIDER_PREFLIGHT_UNNAMED;
    } else if (detail.reasonCode === "provider_runtime_integration_unavailable") {
      detail.message = terminalIntegrationGuidance(request, detail);
    } else {
      detail.message = Object.hasOwn(PROVIDER_PREFLIGHT_GUIDANCE, detail.reasonCode)
        ? PROVIDER_PREFLIGHT_GUIDANCE[detail.reasonCode]
        : `Provider preflight check failed on the execution host: ${detail.reasonCode}.`;
    }
  }
  return detail;
}
