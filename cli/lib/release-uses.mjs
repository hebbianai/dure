// What still uses an installed Dure release. Every source below names releases
// in its own way; a release stays while any of them names it, and nothing is
// removed while one of them cannot be read (`ReleaseUseUnknownError`).
// cli/lib/installed-releases.mjs decides and removes with the answer.
//
// A release is named by its folder under `versions/`, `<version>+<digest>`,
// which occurs nowhere else: so a record, a settings file, a link or a process
// uses a release when its text holds that name, whatever its format. Only
// Hmux's sessions name something else: the Hmux build a release carries.
//
// Not a use: the launch recipes Hmux's ledger keeps for sessions that ended.
// They name a release's folder only on PATH, and a launch that replays one
// takes the channel's current command folder instead, also when the release
// is gone (`current_managed_launch` in crates/dure-app/provider-adapter).

import { lstatSync, readFileSync, readdirSync, readlinkSync, realpathSync, statSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { HOST_INSTALL_BACKUP } from "./backend-install-host.mjs";
import { readIntegrationFolders } from "./integration-folders.mjs";
import { settingsWithoutDure } from "./orchestration-integration-removal.mjs";
import {
  orchestrationIntegrationAccountFiles,
  orchestrationIntegrationFiles,
} from "./orchestration-integration-target.mjs";
import { spawnSync } from "./program-launch.mjs";

/** More than any settings file or record Dure reads here should hold. */
const MAX_TEXT_BYTES = 64 * 1024 * 1024;
const RELEASE_USE_DEADLINE_MS = 60_000;
const MAX_RELEASE_USE_BYTES = 16 * 1024 * 1024;
/** Dure's own files at the top of its home that start programs: the hooks and
 * launchers the backend or the app publishes, and the app's SSH bridges. */
export const PUBLISHED_FILES = /^(managed-|\.command-bridges-)/;
/** The descriptor of a backend that another one still waits to replace. */
const REPLACED = /^control-plane\..+\.replaced\.json$/;
/** Something that may name a release could not be read, so nothing may be
 * removed. `what` is for a person: a path, or what Hmux or the kernel said. */
export class ReleaseUseUnknownError extends Error {
  constructor(what, { cause } = {}) {
    super(`Dure cannot tell which releases are in use: ${what}`, { cause });
    this.name = "ReleaseUseUnknownError";
    this.code = "release_use_unknown";
    this.what = what;
  }
}

function unreadable(path, cause) {
  return new ReleaseUseUnknownError(`${path} could not be read (${cause?.code ?? cause})`, { cause });
}

const isMissing = (error) => error?.code === "ENOENT" || error?.code === "ENOTDIR";

/** Whether nothing is at `path`. A link on the way that leads nowhere, such as
 * a home on a drive that is not mounted, says nothing about what is behind it. */
function isAbsent(path) {
  for (let at = path; ; at = dirname(at)) {
    let stat;
    try {
      stat = lstatSync(at);
    } catch (error) {
      if (isMissing(error) && dirname(at) !== at) continue;
      throw unreadable(at, error);
    }
    if (stat.isSymbolicLink() && at !== path) {
      try {
        statSync(at);
      } catch (error) {
        throw unreadable(at, error);
      }
    }
    return at !== path;
  }
}

/** `read(path)`, or `otherwise` when nothing is there. */
function readIfPresent(path, read, otherwise) {
  try {
    return read(path);
  } catch (error) {
    if (isMissing(error) && isAbsent(path)) return otherwise;
    throw unreadable(path, error);
  }
}

function textAt(path) {
  return readIfPresent(
    path,
    () => {
      const stat = statSync(path);
      if (!stat.isFile()) throw Object.assign(new Error("not a file"), { code: "not a file" });
      if (stat.size > MAX_TEXT_BYTES) throw Object.assign(new Error("too large"), { code: "too large" });
      return readFileSync(path, "utf8");
    },
    null,
  );
}

const entriesOf = (directory) =>
  readIfPresent(directory, () => readdirSync(directory, { withFileTypes: true }), []);

function jsonAt(path) {
  const text = textAt(path);
  if (text === null) return null;
  try {
    return JSON.parse(text);
  } catch (error) {
    throw unreadable(path, Object.assign(error, { code: "not JSON" }));
  }
}

/** A link's own target and where it ends. One that leads nowhere still names
 * what it was made for. */
function linkText(path) {
  const target = readIfPresent(path, () => (lstatSync(path).isSymbolicLink() ? readlinkSync(path) : ""), null);
  if (target === null) return null;
  try {
    return `${target}\n${realpathSync(path)}`;
  } catch (error) {
    if (isMissing(error)) return target;
    throw unreadable(path, error);
  }
}

/** Each file under `paths` with its text, as `use`. */
function* files(use, paths) {
  for (const path of paths) {
    const text = textAt(path);
    if (text !== null) yield { use, by: path, text };
  }
}

function* links(use, paths) {
  for (const path of paths) {
    const text = linkText(path);
    if (text !== null) yield { use, by: path, text };
  }
}

const filesIn = (directory) =>
  entriesOf(directory)
    .filter((entry) => !entry.isDirectory())
    .map((entry) => join(directory, entry.name));

const backendRecord = (dureHome) => join(dureHome, "backend", "control-plane.json");

/** The text sources, in the order a person reads them. Each yields
 * `{ use, by, text }`: what names something, where, and the text it holds. What
 * the text `unless` names as well counts there, not as this use. */
const SOURCES = Object.freeze([
  function* installedCli({ installRoot, commandDirectory }) {
    const current = linkText(join(installRoot, "current"));
    if (current === null) throw new ReleaseUseUnknownError(`${join(installRoot, "current")} is missing`);
    yield { use: "current", by: join(installRoot, "current"), text: current };
    // Dure's own commands, and any link a person made into a release.
    yield* links("command", [...filesIn(commandDirectory), join(installRoot, "bin", "dure")]);
  },
  function* backendRecords({ dureHomes }) {
    for (const dureHome of dureHomes) {
      yield* files("backend_record", [
        backendRecord(dureHome),
        ...filesIn(join(dureHome, "backend")).filter((path) => REPLACED.test(basename(path))),
        ...filesIn(join(dureHome, "backend", "replacement-intents")),
      ]);
    }
  },
  // The links an install replaced, copied as links, which its rollback puts
  // back until the profile is pinned.
  function* installBackup({ homeDirectory }) {
    yield* links("install_backup", filesIn(join(homeDirectory, HOST_INSTALL_BACKUP)));
  },
  function* publishedFiles({ dureHomes }) {
    for (const dureHome of dureHomes) {
      for (const entry of entriesOf(dureHome).filter(({ name }) => PUBLISHED_FILES.test(name))) {
        const path = join(dureHome, entry.name);
        yield* files("published_file", entry.isDirectory() ? filesIn(path) : [path]);
      }
    }
  },
  function* providerSettings({ homeDirectory, dureHomes }) {
    // What a person's own entry names goes on without Dure's integration.
    const rest = new Map(dureHomes.flatMap((dureHome) => [...settingsWithoutDure({ homeDirectory, dureHome })]));
    const files = function* (use, paths) {
      for (const path of paths) {
        const text = textAt(path);
        if (text === null) continue;
        const own = rest.get(path)?.(text) ?? "";
        yield { use: "own_settings", by: path, text: own };
        yield { use, by: path, text, unless: own };
      }
    };
    yield* files("provider_settings", orchestrationIntegrationFiles({ homeDirectory, global: true }));
    for (const dureHome of dureHomes) {
      const accounts = join(dureHome, "accounts");
      for (const account of entriesOf(accounts).filter((entry) => !entry.isFile())) {
        yield* files("provider_settings", orchestrationIntegrationAccountFiles(join(accounts, account.name)));
      }
    }
  },
  // Project folders: the ones the backend knows, and the ones an integration
  // was installed into. A recorded folder that is out of reach, on a drive that
  // is not mounted, names the release its record holds. A project the backend
  // knows names nothing while its folder is not there: its catalog does not
  // say which file system held it, so one that is gone and one that is out of
  // reach look the same.
  function* projectSettings({ dureHomes }) {
    for (const dureHome of dureHomes) {
      const catalog = join(dureHome, "backend-projects.json");
      const projects = jsonAt(catalog)?.projects ?? [];
      if (!Array.isArray(projects) || !projects.every((project) => typeof project?.root === "string")) {
        throw unreadable(catalog, "invalid");
      }
      for (const { root } of projects) {
        yield* files("project_settings", orchestrationIntegrationFiles({ workspaceRoot: root, global: false }));
      }
      let folders;
      try {
        folders = readIntegrationFolders(dureHome);
      } catch (error) {
        throw unreadable(error.path ?? dureHome, error);
      }
      for (const { folder, release, files: paths, outOfReach } of folders) {
        if (outOfReach) yield { use: "project_settings", by: folder, text: release };
        else yield* files("project_settings", paths);
      }
    }
  },
]);

/** The processes that name each release, and the Hmux builds sessions need,
 * as the release's own control plane reads them. */
function readMachineUse(controlPlane, releases, hmuxDiscoveryRoots) {
  const result = spawnSync(controlPlane, ["release-use"], {
    encoding: "utf8",
    // On standard input, or that process would name every release itself.
    input: JSON.stringify({ schemaVersion: 1, releases, hmuxDiscoveryRoots }),
    maxBuffer: MAX_RELEASE_USE_BYTES,
    timeout: RELEASE_USE_DEADLINE_MS,
  });
  const unknown = (said, cause) =>
    new ReleaseUseUnknownError(said || "the running processes and sessions could not be read", { cause });
  if (result.error || result.status !== 0) {
    throw unknown(result.stderr?.trim().replace(/^dure-control-plane: /, ""), result.error);
  }
  try {
    const { processes, sessions } = JSON.parse(result.stdout);
    // The reader runs from a release too, and has ended by now.
    const others = Object.entries(processes).map(([id, pids]) => [id, pids.filter((pid) => pid !== result.pid)]);
    return { processes: Object.fromEntries(others), sessions };
  } catch (cause) {
    throw unknown(null, cause);
  }
}

/** Which of `builds`, the Hmux builds sessions need, a release carries: the
 * ones its own Hmux runtime has compiled in. One that only shares the
 * release's version counts too. */
function carriedBuilds({ version, folder }, builds) {
  if (builds.length === 0) return [];
  const program = readIfPresent(join(folder, "bin", "hmux-runtime"), readFileSync, Buffer.alloc(0));
  return builds.filter((build) => build.split("+", 1)[0] === version || program.includes(build));
}

/**
 * Why each of `releases` (`{ id, version, folder }`) is in use: a map from its id to
 * `{ use, by }` entries, empty for one nothing names. `by` lists the paths,
 * process ids or Hmux build ids that name it. Reads only.
 *
 * The processes come before what they write: one that leaves a record and ends
 * is then seen in one of the two.
 */
export function readReleaseUses(store, releases, { machineUse = readMachineUse } = {}) {
  const uses = new Map(releases.map(({ id }) => [id, new Map()]));
  const add = (id, use, by) => {
    const found = uses.get(id);
    found.set(use, [...(found.get(use) ?? []), by]);
  };
  const roots = store.dureHomes
    .map((dureHome) => jsonAt(backendRecord(dureHome))?.hmuxDiscoveryRoot)
    .filter((root) => typeof root === "string");
  const { processes, sessions } = machineUse(
    store.controlPlane,
    releases.map(({ id }) => id),
    [...new Set(roots)],
  );
  for (const source of SOURCES) {
    for (const { use, by, text, unless = "" } of source(store)) {
      for (const { id } of releases) if (text.includes(id) && !unless.includes(id)) add(id, use, by);
    }
  }
  for (const { id } of releases) for (const pid of processes[id] ?? []) add(id, "process", pid);
  for (const release of releases) {
    for (const build of carriedBuilds(release, Object.keys(sessions))) add(release.id, "session", build);
  }
  return new Map([...uses].map(([id, found]) => [id, [...found].map(([use, by]) => ({ use, by }))]));
}
