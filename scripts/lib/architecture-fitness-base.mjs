import { spawnSync } from "node:child_process";
import { GOD_FILE_ROOTS, isGodFileSource } from "./architecture-fitness.mjs";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { upstreamForkPoint } from "./upstream-main.mjs";

const BASE_VARIABLE = "DURE_ARCHITECTURE_BASE_SHA";
const FULL_SHA = /^[0-9a-f]{40}$/i;
const ZERO_SHA = /^0{40}$/;
// A ref reaches Git after --end-of-options, and still may not look like an
// option or carry whitespace or control characters.
const UNSAFE_REF = /^-|[\0-\x20\x7f]/;
const GOD_FILE_PATHSPECS = GOD_FILE_ROOTS.map((sourceRoot) => `${sourceRoot}/`);

function isInsideGodFileRoot(filename) {
  return GOD_FILE_PATHSPECS.some((prefix) => filename.startsWith(prefix));
}

function requireGit(root, args, label, run) {
  const result = run("git", args, {
    cwd: root,
    encoding: null,
    env: withoutLocalGitOverrides(),
  });
  if (result.status !== 0) {
    throw new Error(
      `architecture fitness Git failed (${label}): ${result.stderr?.toString("utf8").trim() || result.error?.message || `exit ${result.status}`}`,
    );
  }
  return result.stdout;
}

/**
 * The commit a change is compared against for god-file growth:
 * `{ sha, from }` naming how it was chosen, or `{ sha: null, reason }`.
 *
 * Public CI sets DURE_ARCHITECTURE_BASE_SHA to the plan job's verified
 * comparison base, and an empty or all-zero value there means the plan has
 * none. Any other value is a commit SHA or a ref, such as `upstream/main`, and
 * must name a commit. Unset, as in a contributor's checkout, the base is where
 * HEAD forked from the upstream main, so a local run rejects the growth CI
 * rejects.
 */
export function resolveArchitectureFitnessBase(
  root,
  environment = process.env,
  run = spawnSync,
) {
  const value = environment[BASE_VARIABLE];
  if (value === undefined) {
    const forkPoint = upstreamForkPoint(root, { environment, run });
    return forkPoint.sha
      ? { sha: forkPoint.sha, from: `fork point of HEAD on ${forkPoint.ref}` }
      : { sha: null, reason: `${forkPoint.reason}; set ${BASE_VARIABLE} to compare` };
  }
  if (value === "" || ZERO_SHA.test(value)) {
    return { sha: null, reason: `${BASE_VARIABLE} names no base` };
  }
  if (UNSAFE_REF.test(value)) {
    throw new Error(`${BASE_VARIABLE} is not a commit SHA or ref`);
  }
  const sha = requireGit(
    root,
    ["rev-parse", "--verify", "--end-of-options", `${value}^{commit}`],
    `resolve ${BASE_VARIABLE}`,
    run,
  )
    .toString("utf8")
    .trim();
  if (!FULL_SHA.test(sha)) {
    throw new Error(`${BASE_VARIABLE} did not resolve to a commit SHA`);
  }
  return {
    sha: sha.toLowerCase(),
    from: FULL_SHA.test(value) ? BASE_VARIABLE : `${BASE_VARIABLE}=${value}`,
  };
}

function lineCount(source) {
  return source.toString("utf8").split(/\r?\n/).length;
}

// Current counts come from the working tree, so a rename is looked for between
// the base and the working tree too: a move that is staged but not committed
// yet keeps its base count. In CI the working tree is HEAD.
function renamedBasePath(root, sha, filename, run) {
  const output = requireGit(
    root,
    [
      "diff",
      "--find-renames=50%",
      "--diff-filter=R",
      "--name-status",
      "-z",
      sha,
      "--",
      ...GOD_FILE_PATHSPECS,
    ],
    `resolve rename for ${filename}`,
    run,
  );
  if (output.length === 0) return null;
  const fields = output.toString("utf8").split("\0");
  if (fields.at(-1) !== "" || (fields.length - 1) % 3 !== 0) {
    throw new Error(`architecture fitness rename output is malformed: ${filename}`);
  }

  const matches = [];
  for (let index = 0; index < fields.length - 1; index += 3) {
    const [status, oldPath, newPath] = fields.slice(index, index + 3);
    if (
      !/^R[0-9]{3}$/.test(status) ||
      !isInsideGodFileRoot(oldPath) ||
      !isInsideGodFileRoot(newPath)
    ) {
      throw new Error(`architecture fitness rename output is unsafe: ${filename}`);
    }
    if (newPath === filename) matches.push(oldPath);
  }
  if (matches.length > 1) {
    throw new Error(`architecture fitness base rename is ambiguous: ${filename}`);
  }
  return matches[0] ?? null;
}

function pathAtRevision(root, sha, filename, run) {
  const listing = requireGit(
    root,
    ["ls-tree", "-z", "--name-only", sha, "--", `:(literal)${filename}`],
    `inspect ${filename}`,
    run,
  );
  if (listing.length === 0) return false;
  if (!listing.equals(Buffer.from(`${filename}\0`))) {
    throw new Error(`architecture fitness base path is ambiguous: ${filename}`);
  }
  return true;
}

export function readGodFileLinesAtRevision(
  root,
  revision,
  filenames,
  run = spawnSync,
) {
  if (!Array.isArray(filenames)) {
    throw new Error("architecture fitness filenames must be an array");
  }
  if (!FULL_SHA.test(revision) || ZERO_SHA.test(revision)) {
    throw new Error(
      "architecture fitness base must be a full 40-character commit SHA",
    );
  }
  const sha = revision.toLowerCase();
  const resolved = requireGit(
    root,
    ["rev-parse", `${sha}^{commit}`],
    "resolve base",
    run,
  )
    .toString("utf8")
    .trim();
  if (resolved !== sha) {
    throw new Error("architecture fitness base did not resolve exactly");
  }

  const counts = {};
  for (const filename of [...new Set(filenames)].sort()) {
    if (
      typeof filename !== "string" ||
      !isGodFileSource(filename) ||
      filename.includes("\0")
    ) {
      throw new Error("architecture fitness filename is unsafe");
    }
    const baseFilename = pathAtRevision(root, sha, filename, run)
      ? filename
      : renamedBasePath(root, sha, filename, run);
    if (!baseFilename) {
      counts[filename] = 0;
      continue;
    }
    if (
      baseFilename !== filename &&
      !pathAtRevision(root, sha, baseFilename, run)
    ) {
      throw new Error(
        `architecture fitness renamed base path is missing: ${baseFilename}`,
      );
    }
    counts[filename] = lineCount(
      requireGit(
        root,
        ["show", `${sha}:${baseFilename}`],
        `read ${baseFilename}`,
        run,
      ),
    );
  }
  return counts;
}
