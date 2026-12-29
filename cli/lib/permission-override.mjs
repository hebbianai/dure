import { readFileSync } from "node:fs";
import { PROVIDERS, shutdownRefusal } from "./contracts/provider-catalog.mjs";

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
  const ended = action === "start" && shutdownRefusal(provider);
  if (ended) return ended;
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

/** Where questions appear. Whether this start asks also depends on a saved
 * default and the backend's age, so the line doesn't claim it. */
export function terminalApprovalLines(provider, permissionMode) {
  if (permissionMode === "skip_permissions" || permissionMode === "bypass_approvals" || !policyFor(provider)?.terminalApprovalOption) return [];
  return [nameFor(provider) + " shows its questions only in its terminal. A version before 15.5, or one started by an older Dure, runs commands without asking."];
}

export function permissionNotice(provider, override, profile) {
  const policy = policyFor(provider);
  const name = nameFor(provider);
  if (override === "require_approvals" && (policy?.commandApproval === "does_not_ask" || approvalRefusal(profile, provider, override))) {
    return `${name} runs commands without asking, unless you changed that in ${name}.`;
  }
  if (override === "bypass_approvals" && !policy?.skipArgument) {
    return `${name} has no bypass_approvals mode.`;
  }
}
