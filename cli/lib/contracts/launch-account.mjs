import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeysWithOptional } from "./wire-validation.mjs";

/** Keep the original opt-in for registered local and remote logins. */
export function accountChoiceCapability(profile, worktree) {
  return profile?.kind === "credential_reference" && worktree?.kind !== "cloud"
    ? "agent_spawn.account_choice.v1" : "agent_spawn.account_choice.v2";
}

/** Both clients still validate the exact profile and destination on the receipt.
 * Only a cloud retry can restore a journaled default from a registered source. */
export function allowsLaunchAccountChange(choice, notice, worktree, selected, chosen) {
  if (choice !== "app_selected" || !notice || worktree?.environmentId !== undefined) return false;
  if (chosen?.kind === "provider_default") return notice.reason === "planned" && worktree?.kind === "cloud";
  return chosen?.kind === "credential_reference" && chosen.reference_id !== selected.reference_id;
}

export function validAccountNotice(notice, choice) {
  if (!choice || !exactKeysWithOptional(notice, ["reason"], ["limit", "alternative"])) return false;
  const { reason, alternative, limit } = notice;
  if (reason === "planned") return choice === "app_selected" && Object.keys(notice).length === 1;
  return reason === "limit" && validAccountLimit(limit) &&
    (alternative === undefined || (choice === "fixed" && isDureDomainIdV1(alternative)));
}

export function validAccountLimit(limit) {
  return exactKeysWithOptional(limit, ["window", "resetsAtMs"], ["scope"]) &&
    ["5h", "weekly", "usage"].includes(limit.window) && Number.isSafeInteger(limit.resetsAtMs) &&
    limit.resetsAtMs > 0 && Number.isFinite(new Date(limit.resetsAtMs).getTime()) &&
    (limit.scope === undefined || (typeof limit.scope === "string" && /^[\p{L}\p{N}][\p{L}\p{N} ._-]{0,63}$/u.test(limit.scope)));
}
