import { readFileSync } from "node:fs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";

const permissions = JSON.parse(readFileSync(new URL("./provider-permissions.json", import.meta.url), "utf8"));

/** What `--permission-override` takes, each with the permission mode the backend
 * records for it. */
export const PERMISSION_OVERRIDE_MODES = Object.freeze({
  require_approvals: "default",
  auto_edit: "auto_edit",
  bypass_approvals: "skip_permissions",
});

export const isPermissionOverride = (value) =>
  typeof value === "string" && Object.hasOwn(PERMISSION_OVERRIDE_MODES, value);

const policyFor = (provider) => Object.hasOwn(permissions, provider) ? permissions[provider] : undefined;
const nameFor = (provider) => Object.hasOwn(PROVIDERS, provider) ? PROVIDERS[provider].label : provider;

/** Check explicit CLI choices. A resume or a saved default can always restore
 * provider rules, even if those rules do not ask before running commands. */
export function permissionRefusal(provider, override, action = "start") {
  if (override === undefined) return null;
  const policy = policyFor(provider);
  const name = nameFor(provider);
  const code = "permission_mode_unsupported";
  if (action !== "start" && override === "require_approvals") return null;
  if (action === "set" && override === "bypass_approvals" && policy?.skipArgument) return null;
  if (policy?.overrides.length === 0) {
    return { code, message: `${name} can be started only in the Dure app.` };
  }
  if (!policy?.overrides.includes(override)) {
    return { code, message: `${name} does not support ${override}.` };
  }
  if (override === "require_approvals" && policy.commandApproval === "does_not_ask") {
    const saved = policy.overrides.includes("bypass_approvals")
      ? ` If a saved default skips approvals, first run: dure provider-defaults set ${provider} require_approvals.` : "";
    return { code, message: `${name} runs commands without asking, unless you changed that in ${name}. Leave out --permission-override to start it that way.${saved}` };
  }
  return null;
}

export function approvalCapability(provider, override) {
  return override === undefined ? undefined : policyFor(provider)?.approvalCapability;
}

export function approvalRefusal(profile, provider, override) {
  const required = approvalCapability(provider, override);
  if (!required || !profile || profile.expected?.capabilities?.includes(required)) return null;
  const computer = profile.displayName ?? profile.id;
  return {
    code: "permission_mode_unsupported",
    message: `Dure on ${computer} is older and starts ${nameFor(provider)} without asking. Update it there, or leave out --permission-override.`,
  };
}

export const APPROVAL_REFUSALS = Object.freeze({
  approval_check_failed:
    "Dure could not check whether Oh My Pi can ask before running commands. Check that Oh My Pi starts, or leave out --permission-override to use its own approval rules.",
  approval_switch_unavailable:
    "This version of Oh My Pi runs commands without asking. Update Oh My Pi, or leave out --permission-override to use its own approval rules.",
});

/** Resume can replace an existing agent without a spawn preview. Ask its
 * computer before stopping it, including when it already has this mode. */
export async function resumeApprovalRefusal(backend, requestBackend, providerId, override) {
  const problem = approvalRefusal(backend.profile, providerId, override);
  if (problem || override !== "require_approvals" || !policyFor(providerId)?.terminalApprovalOption) return problem;
  const operation = approvalCapability(providerId, override);
  const { result } = await requestBackend(backend.profile, {
    operation, requiredCapabilities: [operation], body: { schemaVersion: 1, providerId },
  }, backend.transportOptions);
  const available = result?.schemaVersion === 1 ? result.available : undefined;
  if (available === true) return null;
  const code = available === false ? "approval_switch_unavailable" : "approval_check_failed";
  return { code, message: APPROVAL_REFUSALS[code] };
}

export function terminalApprovalLines(provider, permissionMode) {
  if (permissionMode === "skip_permissions" || permissionMode === "bypass_approvals") return [];
  const option = policyFor(provider)?.terminalApprovalOption;
  return option
    ? [`${nameFor(provider)} shows approval questions only in its terminal. Versions without ${option} use their own rules.`] : [];
}

export function permissionNotice(provider, override) {
  const policy = policyFor(provider);
  const name = nameFor(provider);
  if (override === "require_approvals" && policy?.commandApproval === "does_not_ask") {
    return `${name} runs commands without asking, unless you changed that in ${name}.`;
  }
  if (override === "bypass_approvals" && !policy?.skipArgument) {
    return `${name} has no bypass_approvals mode.`;
  }
}
