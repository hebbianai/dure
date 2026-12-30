import { sameAgentExecutionProfile } from "./agent-runtime.mjs";
import { validProviderNotice } from "./launch-provider.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { isProviderEffortSelection, isProviderModelSelection, validAutomaticSelection } from "./provider-launch-selection.mjs";
import { exactKeys, exactKeysWithOptional, record } from "./wire-validation.mjs";
import { workLevels } from "./work-levels.mjs";

const revision = (value) => Number.isSafeInteger(value) && value >= 0;
const login = (profile) => profile?.kind === "provider_default" ? exactKeys(profile, ["kind"]) :
  profile?.kind === "credential_reference" && exactKeys(profile, ["kind", "reference_id", "credential_generation"]) &&
  isDureDomainIdV1(profile.reference_id) && isDureDomainIdV1(profile.credential_generation);

export function validLevelRequest(value) {
  return exactKeysWithOptional(value, ["kind"], ["levelRevision", "providerId", "executionProfile"]) &&
    workLevels.includes(value.kind) && (value.levelRevision === undefined || revision(value.levelRevision)) &&
    (value.providerId === undefined || (value.providerId !== "auto" && isDureDomainIdV1(value.providerId))) &&
    (value.executionProfile === undefined || (value.providerId !== undefined && login(value.executionProfile)));
}

// Suggestions and preparations must agree with every pin. The host alone
// resolves its own list. The recorded plan supplies the concrete model.
export function readLevelSelection(wanted, actual, notice) {
  if (!validLevelRequest(wanted?.workLevel) || !record(actual) || !record(notice)) return;
  const { workLevel: decision, ...provider } = notice;
  const { providerId, executionProfile, model, effort } = actual;
  const pin = wanted.workLevel;
  const valid = validProviderNotice(provider) &&
    exactKeys(decision, ["kind", "levelRevision", "reason", "effort"]) &&
    decision.kind === pin.kind && revision(decision.levelRevision) &&
    (pin.levelRevision === undefined || decision.levelRevision === pin.levelRevision) &&
    (pin.providerId === undefined || providerId === pin.providerId) &&
    login(executionProfile) && (pin.executionProfile === undefined ||
      sameAgentExecutionProfile(pin.executionProfile, executionProfile)) &&
    isProviderModelSelection(model) && validAutomaticSelection(providerId, executionProfile, model, model) &&
    isProviderEffortSelection(effort) && decision.effort === effort &&
    (wanted.effort === undefined ? ["fixed", "plenty", "low"].includes(decision.reason)
      : decision.reason === "override" && effort === wanted.effort);
  if (valid) return { provider: providerId, model, effort, levelRevision: decision.levelRevision, notice };
}
