import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeysWithOptional } from "./wire-validation.mjs";

/** How to ask a backend for an account nobody picked, newest first. A backend
 * up to 0.3.83 takes only the second, and leaves the selected account only at
 * its limit. */
export const UNPICKED_ACCOUNT_CHOICES = ["automatic", "app_selected"];

const unpicked = (choice) => UNPICKED_ACCOUNT_CHOICES.includes(choice);

/** Keep the original opt-in for registered local and remote logins. */
export function accountChoiceCapability(profile, worktree, choice) {
  if (choice === "automatic") return "agent_spawn.account_choice.v3";
  return profile?.kind === "credential_reference" && worktree?.kind !== "cloud"
    ? "agent_spawn.account_choice.v1" : "agent_spawn.account_choice.v2";
}

/** Both clients still validate the exact profile and destination on the receipt.
 * Only a cloud retry can restore a journaled default from a registered source. */
export function allowsLaunchAccountChange(choice, notice, worktree, selected, chosen) {
  if (!unpicked(choice) || !notice || worktree?.environmentId !== undefined) return false;
  if (chosen?.kind === "provider_default") return notice.reason === "planned" && worktree?.kind === "cloud";
  return chosen?.kind === "credential_reference" && chosen.reference_id !== selected.reference_id;
}

export function validAccountNotice(notice, choice) {
  if (!choice || !exactKeysWithOptional(notice, ["reason"], ["limit", "alternative", "leftPercent", "resetsAtMs"])) return false;
  const { reason, alternative, limit } = notice;
  if (reason === "planned") return unpicked(choice) && Object.keys(notice).length === 1;
  if (reason === "first") {
    return unpicked(choice) && exactKeysWithOptional(notice, ["reason", "leftPercent"], ["resetsAtMs"]) &&
      Number.isInteger(notice.leftPercent) && notice.leftPercent >= 0 && notice.leftPercent <= 100 &&
      (notice.resetsAtMs === undefined || validResetTime(notice.resetsAtMs));
  }
  return reason === "limit" && exactKeysWithOptional(notice, ["reason", "limit"], ["alternative"]) && validAccountLimit(limit) &&
    (alternative === undefined || (choice === "fixed" && isDureDomainIdV1(alternative)));
}

function validResetTime(ms) {
  return Number.isSafeInteger(ms) && ms > 0 && Number.isFinite(new Date(ms).getTime());
}

export function validAccountLimit(limit, { allowUnknownReset = false } = {}) {
  return exactKeysWithOptional(limit, ["window", "resetsAtMs"], ["scope"]) &&
    ["5h", "weekly", "usage"].includes(limit.window) &&
    (validResetTime(limit.resetsAtMs) || (allowUnknownReset && limit.resetsAtMs === null)) &&
    (limit.scope === undefined || (typeof limit.scope === "string" && /^[\p{L}\p{N}][\p{L}\p{N} ._-]{0,63}$/u.test(limit.scope)));
}
