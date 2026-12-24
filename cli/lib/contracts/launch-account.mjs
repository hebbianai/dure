import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeysWithOptional } from "./wire-validation.mjs";

export const ACCOUNT_CHOICE = "agent_spawn.account_choice.v1";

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
