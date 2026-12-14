import { spawnSync } from "node:child_process";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

// Every pull request is checked against the main branch of this repository.
// A fork clone's `origin` is the fork, whose main can trail it.
const UPSTREAM_REPOSITORY = "hebbianai/dure";
const GITHUB_REPOSITORY_URL =
  /^(?:[a-z][a-z0-9+.-]*:\/\/)?(?:[^@/]+@)?github\.com(?::[0-9]+)?[/:]([^/:]+\/[^/]+?)(?:\.git)?\/?$/i;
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
 * The remote-tracking ref of the upstream main in the clone at `root`, such as
 * `upstream/main`, or null when no candidate remote has one fetched. Reads
 * only local refs; it never fetches.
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
    if (git(["rev-parse", "--verify", "--quiet", `refs/remotes/${name}/main^{commit}`])) {
      return `${name}/main`;
    }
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
  if (!ref) {
    return {
      sha: null,
      reason: `no fetched main of a ${UPSTREAM_REPOSITORY} remote or of origin`,
    };
  }
  const sha = gitReader(root, environment, run)([
    "merge-base",
    "HEAD",
    `refs/remotes/${ref}`,
  ]);
  return sha
    ? { ref, sha }
    : { sha: null, reason: `HEAD shares no fetched history with ${ref}` };
}
