// Which pull requests run the hosted macOS checks themselves (#1598).
//
// The merge queue runs every macOS check a change selects, on the commit it then
// puts on main, so nothing reaches main unchecked. On pull requests the same
// checks took 70% of the account's few macOS runners and found a defect in 2 of
// 139 runs, and a pull request that ran them waited behind the queue for a
// runner, then ran them again in the queue. A pull request therefore leaves them
// to the queue unless somebody asks for them.
import { openPullRequestLabels, repositoryHasLabel } from "./github-labels.mjs";

/** On a pull request: run its macOS checks here as well. */
export const MACOS_LABEL = "ci: macos";
/** On the repository: every pull request runs them, as before (docs/maintainers/ci-switches.md). */
export const MACOS_EVERYWHERE_LABEL = "ci: macos on every pull request";

/**
 * Why somebody asked for the macOS checks on this pull request, or null. A label
 * that can't be read counts as asked: that costs a runner and skips nothing.
 */
export function macosRequest({ api, repository, pullRequest }) {
  try {
    const labels = openPullRequestLabels({ api, repository, pullRequest }).map((name) => name.toLowerCase());
    if (labels.includes(MACOS_LABEL)) return `it has the label "${MACOS_LABEL}"`;
    if (repositoryHasLabel({ api, repository, name: MACOS_EVERYWHERE_LABEL })) {
      return `the repository has the label "${MACOS_EVERYWHERE_LABEL}"`;
    }
    return null;
  } catch (error) {
    return `its labels could not be read (${String(error?.stderr || error?.message || error).trim().split("\n")[0]})`;
  }
}
