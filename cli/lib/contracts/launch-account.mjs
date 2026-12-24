import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeysWithOptional } from "./wire-validation.mjs";

/** Keep the original opt-in for registered local and remote logins. */
export function accountChoiceCapability(profile, worktree) {
  return profile?.kind === "credential_reference" && worktree?.kind !== "cloud"
    ? "agent_spawn.account_choice.v1" : "agent_spawn.account_choice.v2";
}

export function validAccountNotice(notice, choice) {
  if (!choice || !exactKeysWithOptional(notice, ["reason"], ["limit", "alternative"])) return false;
  const { reason, alternative, limit } = notice;
  if (reason === "planned") return choice === "app_selected" && Object.keys(notice).length === 1;
  return reason === "limit" && exactKeysWithOptional(limit, ["window", "resetsAtMs"], ["scope"]) &&
    ["5h", "weekly", "usage"].includes(limit.window) && Number.isSafeInteger(limit.resetsAtMs) &&
    limit.resetsAtMs > 0 && Number.isFinite(new Date(limit.resetsAtMs).getTime()) &&
    (limit.scope === undefined || (typeof limit.scope === "string" && /^[\p{L}\p{N}][\p{L}\p{N} ._-]{0,63}$/u.test(limit.scope))) &&
    (alternative === undefined || (choice === "fixed" && isDureDomainIdV1(alternative)));
}
