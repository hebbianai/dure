// The project folders `dure integration install` wrote an integration into.
// An integration's entries start one release's own files, and a project can
// lie anywhere, so `<DURE_HOME>/integration-folders.json` keeps each folder
// with the release it was given: the release is removed only once that
// folder's settings no longer name it (cli/lib/release-uses.mjs).

import { lstatSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { ensureAppRoot } from "./app-control-location.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readDureCliIdentity } from "./orchestration-integration-bundle.mjs";
import { runOrchestrationIntegrationAction } from "./orchestration-integration.mjs";
import {
  orchestrationIntegrationFiles,
  orchestrationIntegrationProviders,
} from "./orchestration-integration-targets.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

const FILE = "integration-folders.json";
const KIND = "dure.integration_folders";
const MAX_BYTES = 1024 * 1024;
/** Two commands that change the list at once: the later one reads it again. */
const WRITE_ATTEMPTS = 5;

const isPath = (value) => typeof value === "string" && isAbsolute(value);
const isEntry = (entry) =>
  isPath(entry?.folder) &&
  typeof entry.device === "string" &&
  typeof entry.provider === "string" &&
  typeof entry.release === "string" &&
  Array.isArray(entry.files) &&
  entry.files.every(isPath);

function parse(source, path) {
  let document;
  try {
    document = JSON.parse(source);
  } catch (error) {
    throw Object.assign(error, { code: "not JSON", path });
  }
  if (document?.schemaVersion !== 1 || document.kind !== KIND || !Array.isArray(document.folders) ||
      !document.folders.every(isEntry)) {
    throw Object.assign(new Error("integration folders are invalid"), { code: "invalid", path });
  }
  return document.folders;
}

function change(dureHome, update) {
  const path = join(dureHome, FILE);
  for (let attempt = 1; ; attempt += 1) {
    const source = readOwnerFile(path, MAX_BYTES);
    const folders = source === null ? [] : parse(source, path);
    const next = update(folders);
    if (JSON.stringify(next) === JSON.stringify(folders)) return;
    try {
      replaceOwnerStateFile(
        path,
        `${JSON.stringify({ schemaVersion: 1, kind: KIND, folders: next }, null, 2)}\n`,
        source,
      );
      return;
    } catch (error) {
      if (error?.code !== "local_backend_catalog_changed" || attempt === WRITE_ATTEMPTS) throw error;
    }
  }
}

const others = (folders, folder, providers) =>
  folders.filter((entry) => entry.folder !== folder || !providers.includes(entry.provider));

/**
 * Runs `dure integration <action>` on this computer. One that writes into a
 * folder of its own, a project or an `--install-root`, is recorded before its
 * files change, so no release it starts is ever unknown. The settings in the
 * person's home need no record. Windows removes no releases, so it keeps none.
 */
export function runRecordedIntegrationAction(action, options) {
  const { cliScriptPath, dureHome, installRoot, homeDirectory, global, provider } = options;
  const ownFolder = installRoot !== undefined || !global;
  if (!ownFolder || process.platform === "win32") return runOrchestrationIntegrationAction(action, options);
  const workspaceRoot = options.workspaceRoot ?? process.cwd();
  const folder = resolve(installRoot ?? workspaceRoot);
  const providers = orchestrationIntegrationProviders(provider);
  if (action === "install" || action === "update") {
    ensureAppRoot(dureHome);
    const { device } = nearest(folder);
    const release = readDureCliIdentity(cliScriptPath).version;
    const location = { homeDirectory, workspaceRoot, global, installRoot };
    change(dureHome, (folders) => [
      ...others(folders, folder, providers),
      ...providers.map((name) => ({
        folder,
        device,
        provider: name,
        release,
        files: orchestrationIntegrationFiles({ ...location, provider: name }),
      })),
    ]);
  }
  const receipts = runOrchestrationIntegrationAction(action, options);
  if (action === "uninstall") change(dureHome, (folders) => others(folders, folder, providers));
  return receipts;
}

/** The file system at `folder`, or at the nearest folder above it that is there. */
function nearest(folder) {
  for (let at = folder; ; at = dirname(at)) {
    try {
      return { at, device: lstatSync(at, { bigint: true }).dev.toString() };
    } catch (error) {
      if ((error?.code !== "ENOENT" && error?.code !== "ENOTDIR") || dirname(at) === at) throw error;
    }
  }
}

/** Where a recorded folder stands: there, gone, or out of reach, when the file
 * system that held it is not the one at its place now. */
function standing({ folder, device }) {
  try {
    const found = nearest(folder);
    if (found.at === folder) return "there";
    return found.device === device ? "gone" : "out_of_reach";
  } catch {
    return "out_of_reach";
  }
}

/** Every recorded folder that is not gone, with `outOfReach` for one whose
 * settings cannot be read now. Throws when the list itself cannot be. */
export function readIntegrationFolders(dureHome) {
  const path = join(dureHome, FILE);
  const source = readOwnerFile(path, MAX_BYTES);
  if (source === null) return [];
  return parse(source, path)
    .map((entry) => ({ entry, stands: standing(entry) }))
    .filter(({ stands }) => stands !== "gone")
    .map(({ entry, stands }) => ({ ...entry, outOfReach: stands === "out_of_reach" }));
}
