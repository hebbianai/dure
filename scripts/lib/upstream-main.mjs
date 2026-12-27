import { spawnSync } from "node:child_process";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

// Every pull request is checked against the main branch of this repository.
// A fork clone's `origin` is the fork, whose main can trail it.
const UPSTREAM_REPOSITORY = "hebbianai/dure";
const NO_UPSTREAM_MAIN = `no fetched main of a ${UPSTREAM_REPOSITORY} remote or of origin`;
// GitHub's HTTPS and SSH forms, including SSH over port 443 at ssh.github.com.
// A host alias from the person's SSH config can't be told apart here; such a
// clone compares with origin, and the check prints the ref it used.
const GITHUB_REPOSITORY_URL =
  /^(?:[a-z][a-z0-9+.-]*:\/\/)?(?:[^@/]+@)?(?:www\.|ssh\.)?github\.com(?::[0-9]+)?[/:]([^/:]+\/[^/]+?)(?:\.git)?\/?$/i;
// Among remotes of the upstream repository, the conventional names come first.
const PREFERRED_REMOTE_NAMES = ["upstream", "origin"];

function namesUpstream(url) {
  const repository = GITHUB_REPOSITORY_URL.exec(url)?.[1];
  return repository?.toLowerCase() === UPSTREAM_REPOSITORY;
}

function preference(name) {
  const rank = PREFERRED_REMOTE_NAMES.indexOf(name);
  return rank === -1 ? PREFERRED_REMOTE_NAMES.length : rank;
}

/**
 * The remotes whose `main` a local check compares with, most preferred first:
 * every remote of the upstream repository (`upstream`, then `origin`, then the
 * others by name), and `origin` last when it names another repository.
 */
export function upstreamRemoteCandidates(remotes) {
  const upstream = remotes
    .filter(({ url }) => namesUpstream(url))
    .map(({ name }) => name)
    .sort((left, right) => preference(left) - preference(right) || left.localeCompare(right));
  const hasOrigin = remotes.some(({ name }) => name === "origin");
  return hasOrigin && !upstream.includes("origin") ? [...upstream, "origin"] : upstream;
}

function gitReader(root, environment, run) {
  return (args) => {
    const result = run("git", args, {
      cwd: root,
      encoding: "utf8",
      env: withoutLocalGitOverrides(environment),
    });
    return result.status === 0 ? result.stdout.trim() : null;
  };
}

/**
 * The remote-tracking ref of the upstream main in the clone at `root`, in full
 * (`refs/remotes/upstream/main`) so that a local branch of the same short name
 * can't stand in for it, or null when no candidate remote has one fetched.
 * Reads only local refs; it never fetches.
 */
export function upstreamMainRef(
  root,
  { environment = process.env, run = spawnSync } = {},
) {
  const git = gitReader(root, environment, run);
  // `git remote get-url` applies the URL rewrites of the person's Git config.
  const remotes = (git(["remote"]) ?? "")
    .split("\n")
    .filter(Boolean)
    .map((name) => ({ name, url: git(["remote", "get-url", name]) ?? "" }));
  for (const name of upstreamRemoteCandidates(remotes)) {
    const ref = `refs/remotes/${name}/main`;
    if (git(["rev-parse", "--verify", "--quiet", `${ref}^{commit}`])) return ref;
  }
  return null;
}

/**
 * Where HEAD forked from the upstream main: `{ ref, sha }`, or `{ sha: null,
 * reason }` when the clone has no upstream main or shares no history with it.
 * Comparing with the fork point, not the tip, keeps a branch that is behind
 * main from counting main's own commits as its change.
 */
export function upstreamForkPoint(
  root,
  { environment = process.env, run = spawnSync } = {},
) {
  const ref = upstreamMainRef(root, { environment, run });
  if (!ref) return { sha: null, reason: NO_UPSTREAM_MAIN };
  const sha = gitReader(root, environment, run)(["merge-base", "HEAD", ref]);
  return sha
    ? { ref, sha }
    : { sha: null, reason: `HEAD shares no fetched history with ${ref}` };
}

/**
 * The upstream main's newest fetched commit: `{ ref, sha }`, or `{ sha: null,
 * reason }` when the clone has none. A check that a change follows main, such
 * as the numbering of store steps, compares with the tip.
 */
export function upstreamMainTip(
  root,
  { environment = process.env, run = spawnSync } = {},
) {
  const ref = upstreamMainRef(root, { environment, run });
  if (!ref) return { sha: null, reason: NO_UPSTREAM_MAIN };
  return { ref, sha: gitReader(root, environment, run)(["rev-parse", "--verify", `${ref}^{commit}`]) };
}
