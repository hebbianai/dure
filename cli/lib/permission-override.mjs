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

export function terminalApprovalLines(provider) {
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
