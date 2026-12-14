import { isProviderEffortSelection, isProviderModelSelection } from "./contracts/provider-launch-selection.mjs";

/** The model and effort a new Run starts on, for dure run --help. */
export const RUN_LAUNCH_SELECTION_HELP = `--model MODEL and --effort EFFORT start the provider on that model and reasoning effort instead of
the ones its own configuration selects, as dure schedule create does. The backend checks neither against
a list of known values, and refuses a provider that takes no such selection before anything starts.`;

/** Whether --model or --effort was given; only a command that plans a new Run takes them. */
export function hasLaunchSelection(opts) {
  return opts.model !== undefined || opts.effort !== undefined;
}

/** Whether a given --model or --effort is not a value a provider can be passed. */
export function invalidLaunchSelection(opts) {
  return (opts.model !== undefined && !isProviderModelSelection(opts.model)) ||
    (opts.effort !== undefined && !isProviderEffortSelection(opts.effort));
}
