import { validProjectPath } from "../project-contract.mjs";
import {
  isAbsoluteNativeGitPathV1,
  isGitCheckoutInstanceV1,
  sameGitCheckoutInstanceV1,
} from "./git-checkout-identity.mjs";
import { exactKeys, exactKeysWithOptional } from "./wire-validation.mjs";

const GIT_OBJECT_ID = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
const UTF8 = new TextEncoder();

function validCheckoutReference(value) {
  return exactKeys(value, ["canonicalPath", "gitCommonDir", "gitDir", "branch", "head"]) &&
    [value.canonicalPath, value.gitCommonDir, value.gitDir].every(isAbsoluteNativeGitPathV1) &&
    typeof value.branch === "string" && value.branch.length > 0 &&
    typeof value.head === "string" && GIT_OBJECT_ID.test(value.head);
}

export function selectedCheckoutReference(worktree) {
  return {
    canonicalPath: worktree.instance.canonicalPath,
    gitCommonDir: worktree.instance.gitCommonDir,
    gitDir: worktree.instance.gitDir,
    branch: worktree.branch,
    head: worktree.base_commit_sha,
  };
}

export function checkoutRegistrationMatches(worktree, registration) {
  return isGitCheckoutInstanceV1(registration?.instance) &&
    sameGitCheckoutInstanceV1(worktree.instance, registration.instance);
}

// The provider determines which opaque ID is required. Preserve the
// published scope when present, and never translate a name into an ID.
function validPlaceId(id) {
  return typeof id === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_~-]{0,255}$/.test(id);
}

// The shipped cloud adapters that can attach to a retained conversation.
export function canResumeCloud(providerId) {
  return providerId === "codex" || providerId === "claude";
}

export function validCloudEnvironment(providerId, id) {
  if (providerId === "antigravity") return validPlaceId(id);
  return providerId === "codex" && validPlaceId(id) &&
    /^(?:[a-zA-Z0-9][a-zA-Z0-9_-]*~)?asenvcfg_[a-zA-Z0-9][a-zA-Z0-9_-]*$/.test(id) &&
    !/(?:^|~)asenvcfg_base$/.test(id);
}

export function validWorktree(value, { allowUnresolvedBase = false, allowCloud = !allowUnresolvedBase } = {}) {
  if (exactKeys(value, ["kind"]) && value.kind === "project_root") return true;
  if (value?.kind === "cloud") {
    return allowCloud && exactKeysWithOptional(value, ["kind"], ["environmentId"]) &&
      (value.environmentId === undefined || validPlaceId(value.environmentId));
  }
  // A preview may name an existing linked worktree only by its root folder;
  // the backend observes it and plans the same existing checkout.
  if (value?.kind === "existing_checkout_path") {
    return allowUnresolvedBase && exactKeys(value, ["kind", "path"]) && validProjectPath(value.path);
  }
  if (value?.kind === "existing_checkout") {
    if (allowUnresolvedBase && exactKeys(value, ["kind", "reference"])) return validCheckoutReference(value.reference);
    return exactKeys(value, ["kind", "instance", "branch", "base_commit_sha"]) &&
      isGitCheckoutInstanceV1(value.instance) && validCheckoutReference(selectedCheckoutReference(value));
  }
  const keys = allowUnresolvedBase && value?.base_commit_sha === undefined
    ? ["kind", "branch"]
    : ["kind", "base_commit_sha", "branch"];
  return (
    exactKeysWithOptional(value, keys, ["checkout_path", "branch_mode"]) &&
    value.kind === "dedicated" &&
    (value.branch_mode === undefined || value.branch_mode === "create" || value.branch_mode === "existing") &&
    (value.checkout_path === undefined || validProjectPath(value.checkout_path)) &&
    (allowUnresolvedBase && value.base_commit_sha === undefined
      ? true
      : GIT_OBJECT_ID.test(value.base_commit_sha)) &&
    validBranch(value.branch)
  );
}

/**
 * Whether a plan may carry `value` as its branch: a conservative subset of
 * Git's ref-name rules, bounded to 256 bytes. `valid_branch` in
 * crates/dure-app/src/agent_spawn/worktree.rs is the native copy; both are
 * held to crates/dure-app/testdata/worktree-names-v1.json.
 */
export function validBranch(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    UTF8.encode(value).length <= 256 &&
    !value.startsWith("-") &&
    !value.startsWith("/") &&
    !value.endsWith(".") &&
    !value.endsWith("/") &&
    !value.endsWith(".lock") &&
    value !== "@" &&
    !value.includes("..") &&
    !value.includes("@{") &&
    !value.includes("//") &&
    !value.split("/").some(
      (component) =>
        component.length === 0 ||
        component.startsWith(".") ||
        component.endsWith(".lock"),
    ) &&
    ![...value].some((character) => {
      const codePoint = character.codePointAt(0);
      return (
        codePoint <= 0x1f ||
        codePoint === 0x7f ||
        " ~^:?*[\\".includes(character)
      );
    })
  );
}

/** Replaces each character outside Unicode Alphabetic and Number, `-` and `_` with one `-`. */
export function sanitizeWorktreeSegment(segment) {
  return [...segment]
    .map((character) => (/[\p{Alphabetic}\p{N}_-]/u.test(character) ? character : "-"))
    .join("");
}

/**
 * The worktree directory for a branch: its last `/` segment, sanitized, after
 * surrounding Unicode White_Space and trailing `/` are dropped. The trim names
 * White_Space because that is what Rust's `str::trim` removes, while
 * `String.prototype.trim` also removes U+FEFF and keeps U+0085.
 * `worktree_directory_name` in crates/dure-app/src/agent_spawn/worktree.rs is
 * the native copy; both are held to crates/dure-app/testdata/worktree-names-v1.json.
 */
export function worktreeDirectoryName(branch) {
  const trimmed = branch
    .replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "")
    .replace(/\/+$/u, "");
  return sanitizeWorktreeSegment(trimmed.slice(trimmed.lastIndexOf("/") + 1));
}
