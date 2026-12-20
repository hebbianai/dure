import { spawnSync } from "node:child_process";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

const FULL_SHA = /^[0-9a-f]{40}$/i;
const ZERO_SHA = /^0{40}$/;
// A ref reaches Git after --end-of-options, and still may not look like an
// option or carry whitespace or control characters.
const UNSAFE_REF = /^-|[\0-\x20\x7f]/;

/**
 * The commit a check compares a change with, as an environment variable names
 * it: `{ sha, from }`, or `{ sha: null, reason }`.
 *
 * Public CI sets the variable to the plan job's verified comparison base, and
 * an empty or all-zero value there means the plan has none. Any other value is
 * a commit SHA or a ref, such as `upstream/main`, and must name a commit.
 * `check` names the check in a Git error.
 */
export function resolveComparisonBase(root, { variable, value, check, run = spawnSync }) {
  if (value === "" || ZERO_SHA.test(value)) {
    return { sha: null, reason: `${variable} names no base` };
  }
  if (UNSAFE_REF.test(value)) {
    throw new Error(`${variable} is not a commit SHA or ref`);
  }
  const result = run("git", ["rev-parse", "--verify", "--end-of-options", `${value}^{commit}`], {
    cwd: root,
    encoding: null,
    env: withoutLocalGitOverrides(),
  });
  if (result.status !== 0) {
    throw new Error(
      `${check} Git failed (resolve ${variable}): ${result.stderr?.toString("utf8").trim() || result.error?.message || `exit ${result.status}`}`,
    );
  }
  const sha = result.stdout.toString("utf8").trim();
  if (!FULL_SHA.test(sha)) {
    throw new Error(`${variable} did not resolve to a commit SHA`);
  }
  return {
    sha: sha.toLowerCase(),
    from: FULL_SHA.test(value) ? variable : `${variable}=${value}`,
  };
}
