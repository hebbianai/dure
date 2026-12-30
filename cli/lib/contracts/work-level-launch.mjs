import { sameAgentExecutionProfile } from "./agent-runtime.mjs";
import { validProviderNotice, validProviderReason } from "./launch-provider.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { isProviderEffortSelection, isProviderModelSelection, validAutomaticSelection } from "./provider-launch-selection.mjs";
import { exactKeys, exactKeysWithOptional, record } from "./wire-validation.mjs";
import { workLevels } from "./work-levels.mjs";

export const WORK_LEVEL = "agent_spawn.work_level.v1";
export const QUEUED_WORK_LEVEL = "agent_spawn.queue.work_level.v1";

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
export function readLevelSelection(wanted, actual, notice, { preparation = false } = {}) {
  if (!validLevelRequest(wanted?.workLevel) || !record(actual) || !record(notice)) return;
  const { workLevel: decision, ...provider } = notice;
  const { providerId, executionProfile, model, effort } = actual;
  const pin = wanted.workLevel;
  const valid = validProviderNotice(provider) &&
    record(decision) && validProviderReason(decision.reason) &&
    decision.kind === pin.kind && revision(decision.levelRevision) &&
    // A queued start may have planned against a later list. A suggestion
    // still has to describe the revision that the caller asked about.
    (pin.levelRevision === undefined || decision.levelRevision === pin.levelRevision ||
      (preparation && provider.reason === "planned")) &&
    (pin.providerId === undefined || providerId === pin.providerId) &&
    login(executionProfile) && (pin.executionProfile === undefined ||
      sameAgentExecutionProfile(pin.executionProfile, executionProfile)) &&
    isProviderModelSelection(model) && validAutomaticSelection(providerId, executionProfile, model, model) &&
    isProviderEffortSelection(effort) && decision.effort === effort &&
    (wanted.effort === undefined ? decision.reason !== "override"
      : decision.reason === "override" && effort === wanted.effort);
  if (valid) return { provider: providerId, model, effort, levelRevision: decision.levelRevision, notice };
}
