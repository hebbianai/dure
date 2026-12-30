import { quotaGroupForModel } from "./account-switch-limit.mjs";

/** Shared opaque provider tokens, safe to pass as quoted argv values. Models may
 * include provider namespaces, model variants, and context qualifiers such as [1m]. */
export function isProviderModelSelection(value) {
  return typeof value === "string" && /^[A-Za-z0-9][A-Za-z0-9._\[\]/:-]{0,255}$/u.test(value);
}

export function isProviderEffortSelection(value) {
  return typeof value === "string" && /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/u.test(value);
}

/** Only a Gemini pick may supply a model the person left unspecified. */
export function validAutomaticSelection(provider, profile, model, requested) {
  if (model !== undefined && !isProviderModelSelection(model)) return false;
  // Older hosts can return a saved login whose adapter has no sign-in check.
  if (provider === "antigravity") {
    return profile?.kind === "credential_reference" && quotaGroupForModel(model, ["Gemini"]) !== null &&
      (requested === undefined || model === requested);
  }
  return (provider === "claude" || provider === "codex") && model === requested;
}
