/**
 * Whether one commit's changes are already in another, decided offline from
 * the local object store.
 *
 * Pull requests land as squash commits, so a finished branch is rarely an
 * ancestor of main. Its changes are still in main when merging it changes
 * nothing: a trial merge writes back main's own tree. A conflict, or a later
 * edit of the same lines on either side, reads as not integrated — the
 * conservative answer for every caller.
 */

import { spawnSync } from "node:child_process";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

const OBJECT_ID = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

function gitResult(root, args) {
  return spawnSync("git", args, {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
    stdio: ["ignore", "pipe", "pipe"],
  });
}

/** Both streams: merge-tree reports a conflict on stdout, and an unrelated
 *  stderr warning must not hide it. */
function failed(result) {
  return {
    status: "failed",
    detail: [result.error?.message, result.stderr, result.stdout]
      .map((text) => text?.trim())
      .filter(Boolean)
      .join("\n"),
  };
}

function objectId(root, revision) {
  const result = gitResult(root, [
    "rev-parse",
    "--verify",
    "--quiet",
    "--end-of-options",
    revision,
  ]);
  const id = result.status === 0 ? result.stdout.trim() : "";
  return OBJECT_ID.test(id) ? id : null;
}

/**
 * Merge `head` into `target` without touching a worktree, index or ref.
 *
 * @returns {{ status: "integrated", tree: string }
 *   | { status: "diverged", tree: string, targetTree: string }
 *   | { status: "failed", detail: string }}
 *   `integrated` when the merge writes back `target`'s tree; `failed` for a
 *   conflict or any question Git could not answer.
 */
export function trialMerge(root, head, target) {
  const merge = gitResult(root, ["merge-tree", "--write-tree", head, target]);
  if (merge.status !== 0) return failed(merge);
  const tree = merge.stdout.trim().split("\n", 1)[0];
  if (!OBJECT_ID.test(tree)) {
    return { status: "failed", detail: "merge-tree wrote no tree id" };
  }
  const targetTree = objectId(root, `${target}^{tree}`);
  if (targetTree === null) {
    return { status: "failed", detail: "target has no tree" };
  }
  return tree === targetTree
    ? { status: "integrated", tree }
    : { status: "diverged", tree, targetTree };
}

/**
 * True when `head`'s changes are already in `target`: it is an ancestor, or a
 * trial merge writes back `target`'s tree. Both revisions resolve once, so a
 * concurrent fetch cannot split the two checks. Anything Git cannot answer —
 * an unborn head, a missing ref, unrelated histories — is false.
 */
export function isIntegrated(root, head, target) {
  const headCommit = objectId(root, `${head}^{commit}`);
  const targetCommit = objectId(root, `${target}^{commit}`);
  if (headCommit === null || targetCommit === null) return false;
  const ancestry = gitResult(root, [
    "merge-base",
    "--is-ancestor",
    headCommit,
    targetCommit,
  ]);
  if (ancestry.status === 0) return true;
  if (ancestry.status !== 1) return false;
  return trialMerge(root, headCommit, targetCommit).status === "integrated";
}
