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

/** Only check choices made on the command line. A Run can also carry the
 * provider's ordinary rules on behalf of the app, a hand-off or a schedule. */
export function permissionRefusal(provider, override) {
  if (override === undefined) return null;
  const policy = Object.hasOwn(permissions, provider) ? permissions[provider] : undefined;
  const name = Object.hasOwn(PROVIDERS, provider) ? PROVIDERS[provider].label : provider;
  const code = "permission_mode_unsupported";
  if (!policy?.overrides.includes(override)) {
    return { code, message: `${name} does not support ${override}.` };
  }
  if (override === "require_approvals" && policy.commandApproval === "does_not_ask") {
    return { code, message: `${name} runs commands without asking. Leave out --permission-override to start by ${name}’s own rules.` };
  }
  return null;
}
