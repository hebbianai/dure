import { isProviderEffortSelection, isProviderModelSelection } from "./provider-launch-selection.mjs";
import { record } from "./wire-validation.mjs";

/** Canonical English for the service choice in Run and the desktop composer. */
export const AUTO_HELP = "Takes the service with the most usage left.";
export const workLevels = Object.freeze(["hard", "medium", "easy"]);
export const WORK_LEVEL_HELP = Object.freeze({
  hard: "For difficult work, such as design, hard bugs and large changes.",
  medium: "For everyday work.",
  easy: "For small, quick jobs.",
});

// Match the wire grammar, independent of this client's installed providers,
// model list and effort ladder. Keep newer effort fields intact on edits.
export function validChoice(choice) {
  if (!record(choice)) return false;
  const { providerId, model, effort } = choice;
  if (typeof providerId !== "string" || providerId.length > 128 ||
      !/^[a-z](?:[._-]?[a-z0-9])*$/.test(providerId) || !isProviderModelSelection(model) ||
      !record(effort) || !isProviderEffortSelection(effort.kind)) return false;
  if (effort.kind === "fixed") return isProviderEffortSelection(effort.value);
  if (effort.kind === "auto") return isProviderEffortSelection(effort.low) && isProviderEffortSelection(effort.high);
  return true;
}

export function validWorkLevels(value) {
  if (!record(value) || value.schemaVersion !== 1 || !Number.isSafeInteger(value.revision) ||
      value.revision < 0 || !record(value.levels) || !record(value.levelRevisions)) return false;
  const hasRevision = (level) => {
    const seen = value.levelRevisions[level];
    return Number.isSafeInteger(seen) && seen >= 0 && seen <= value.revision;
  };
  return workLevels.every(hasRevision) && Object.keys(value.levelRevisions).every(hasRevision) &&
    Object.entries(value.levels).every(([level, choices]) =>
      hasRevision(level) && Array.isArray(choices) && choices.every(validChoice));
}
