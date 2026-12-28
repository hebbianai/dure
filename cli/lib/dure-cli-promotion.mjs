import {
  chmodSync,
  closeSync,
  constants,
  copyFileSync,
  cpSync,
  existsSync,
  fchmodSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readlinkSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmdirSync,
  rmSync,
  symlinkSync,
} from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";
import { validateControlPlaneBundleIdentity } from "./control-plane-contract.mjs";
import { buildSequence, executableBits, INSTALL_SIGNATURE, parseMetadata } from "./dure-cli-channel-launcher.mjs";
import {
  installProgram,
  moveInstalled,
  pointAtFolder,
  programName,
  restoreFolderPointer,
  WINDOWS,
} from "./installed-paths.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { validateOrchestrationPayloadIdentity } from "./orchestration-integration.mjs";
import {
  acquireDureCliMutationLock,
  releaseDureCliMutationLock,
} from "./dure-cli-mutation-lock.mjs";

const COMMAND = "dure";
const COMMAND_SCRIPT = `${COMMAND}.mjs`;
/** The command's file: a link to the script, or on Windows a program that
 * starts it (`cli_command.rs`). */
const COMMAND_FILE = programName(COMMAND);
const CONTROL_PLANE_COMMAND = programName("dure-control-plane");
const CLAUDE_RELAY_COMMAND = programName("dure-claude-process-relay");
const COMPATIBILITY_COMMANDS = ["hebbian-ade", "hebbian-ide"];
/** Where the person's commands go when nobody names a folder. Windows has no
 * usual folder for them, so there the installation's own one is it. */
const defaultCommandDirectory = (installRoot) =>
  WINDOWS ? join(installRoot, "bin") : join(homedir(), ".local", "bin");
/** The commands an install links in the person's command directory. */
const DURE_CLI_COMMANDS = Object.freeze([
  COMMAND,
  CONTROL_PLANE_COMMAND,
  ...COMPATIBILITY_COMMANDS,
]);
const LEGACY_METADATA_LIMIT_BYTES = 64 * 1024;

function pathExists(pathname) {
  try {
    lstatSync(pathname);
    return true;
  } catch (error) {
    if (error?.code === "ENOENT") return false;
    throw error;
  }
}

// Group and other write access, which an installed version never keeps: the
// backend refuses a provider file other users can change
// (claude-structured-runtime.mjs), and a checkout or archive extracted under
// umask 002 gives every file that access. Windows modes have no such bits.
const OTHERS_WRITE = WINDOWS ? 0 : 0o022;

// Settles the modes of the installed version at `targetPath`: no group or other
// write access, and the executable bits of `sourcePath`, which the artifact
// identity includes and a copy can lose to the caller's umask.
function settleInstalledModes(targetPath, sourcePath = targetPath) {
  const source = lstatSync(sourcePath);
  if (source.isSymbolicLink()) return;
  const target = lstatSync(targetPath);
  let mode = target.mode & ~OTHERS_WRITE;
  if (source.isDirectory()) {
    for (const entry of readdirSync(sourcePath)) {
      settleInstalledModes(join(targetPath, entry), join(sourcePath, entry));
    }
  } else if (source.isFile()) {
    mode = (mode & ~0o111) | executableBits(source.mode);
  } else {
    throw new Error("Dure CLI payload contains an unsupported entry");
  }
  if (mode !== target.mode) chmodEntry(targetPath, target, mode);
}

// Sets the mode of the entry `seen` describes, never of one a link put in its
// place: whoever can write the tree could swap one in.
function chmodEntry(pathname, seen, mode) {
  const descriptor = openSync(pathname, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const opened = fstatSync(descriptor);
    if (opened.dev !== seen.dev || opened.ino !== seen.ino) {
      throw new Error("Dure CLI payload changed while its modes were settled");
    }
    fchmodSync(descriptor, mode);
  } finally {
    closeSync(descriptor);
  }
}

// Existing installations prove ownership and their own immutable bytes. They
// are being replaced, so they need not implement the incoming CLI's contract.
function validateOwnedVersion(sourceVersionDirectory) {
  const source = realpathSync(sourceVersionDirectory);
  if (basename(dirname(source)) !== "versions") {
    throw new Error("Dure CLI source is not an immutable installed version");
  }
  const metadata = parseMetadata(source);
  if (
    metadata.schemaVersion !== 3 ||
    !/^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/.test(metadata.buildId) ||
    !/^[a-f0-9]{64}$/.test(metadata.sourceDigest) ||
    typeof metadata.packageVersion !== "string" ||
    basename(source) !== metadata.buildId ||
    metadata.command !== COMMAND ||
    metadata.controlPlaneCommand !== CONTROL_PLANE_COMMAND ||
    JSON.stringify(metadata.compatibilityCommands) !==
      JSON.stringify(COMPATIBILITY_COMMANDS) ||
    metadata.bundle?.schemaVersion !== 2
  ) {
    throw new Error("Dure CLI source metadata is invalid");
  }
  const commandPath = join(source, "bin", COMMAND_FILE);
  if (
    WINDOWS
      ? !lstatSync(commandPath).isFile()
      : !lstatSync(commandPath).isSymbolicLink() || readlinkSync(commandPath) !== COMMAND_SCRIPT
  ) {
    throw new Error(`Dure CLI source ${COMMAND} entrypoint is invalid`);
  }
  const script = lstatSync(join(source, "bin", COMMAND_SCRIPT));
  if (script.isSymbolicLink() || !script.isFile()) {
    throw new Error(`Dure CLI source ${COMMAND_SCRIPT} is not an immutable file`);
  }
  for (const command of WINDOWS ? [] : COMPATIBILITY_COMMANDS) {
    const pathname = join(source, "bin", command);
    if (!lstatSync(pathname).isSymbolicLink() || readlinkSync(pathname) !== COMMAND) {
      throw new Error(`Dure CLI source ${command} alias is invalid`);
    }
  }
  return { metadata, source };
}

function validatePreparedVersion(sourceVersionDirectory) {
  const { metadata, source } = validateOwnedVersion(sourceVersionDirectory);
  for (const command of [
    CONTROL_PLANE_COMMAND,
    CLAUDE_RELAY_COMMAND,
  ]) {
    const pathname = join(source, "bin", command);
    const stat = lstatSync(pathname);
    if (stat.isSymbolicLink() || !stat.isFile()) {
      throw new Error(`Dure CLI source ${command} is not an immutable file`);
    }
  }
  for (const relativePath of [
    ["orchestration-integration", "SKILL.md"],
    ["orchestration-integration", "mcp.json"],
    ["orchestration-integration", "lifecycle.json"],
    ["lib", "orchestration-client.mjs"],
    ["lib", "orchestration-command.mjs"],
    ["lib", "orchestration-backend-transport.mjs"],
    ["lib", "orchestration-lifecycle.mjs"],
    ["lib", "orchestration-mcp-server.mjs"],
    ["lib", "orchestration-next-work.mjs"],
    ["lib", "orchestration-integration.mjs"],
    ["lib", "control-plane-build-identity.json"],
    ["lib", "control-plane-contract.mjs"],
    ["lib", "backend-profiles.mjs"],
    ["lib", "backend-ssh-references.mjs"],
    ["lib", "backend-transport.mjs"],
    ["lib", "schedule-client.mjs"],
    ["lib", "dure-cli-channel-launcher.mjs"],
    ["provider-drivers", "claude", "package.json"],
    ["provider-drivers", "claude", "sdk-runtime.mjs"],
    ["provider-drivers", "claude", "claude-runtime-artifact.mjs"],
    ["provider-drivers", "claude", "claude-runtime-provision.mjs"],
    ["provider-drivers", "claude", "program-launch.mjs"],
    ["provider-drivers", "claude", "shared-sdk-host-entrypoint.mjs"],
    [
      "provider-drivers",
      "claude",
      "node_modules",
      "@anthropic-ai",
      "claude-agent-sdk",
      "package.json",
    ],
  ]) {
    const pathname = join(source, "bin", ...relativePath);
    if (!lstatSync(pathname).isFile()) {
      throw new Error(`Dure CLI orchestration payload is invalid: ${pathname}`);
    }
  }
  validateControlPlaneBundleIdentity(
    metadata.bundle.controlPlane,
    join(source, "bin", CONTROL_PLANE_COMMAND),
  );
  validateOrchestrationPayloadIdentity(
    metadata.bundle.orchestration,
    join(source, "bin", COMMAND_SCRIPT),
  );
  return { metadata, source };
}

/** Whether `versionRoot` may hold an installation from before schema 3, which
 * Windows never had. */
function schemaTwoVersionOwnedByDure(versionRoot) {
  return !WINDOWS && schemaTwoVersion(versionRoot);
}

function replaceSymlink(target, linkPath) {
  const temporaryLink = join(
    dirname(linkPath),
    `.dure-link-${process.pid}-${basename(linkPath)}`,
  );
  rmSync(temporaryLink, { force: true });
  symlinkSync(target, temporaryLink);
  renameSync(temporaryLink, linkPath);
}

function schemaTwoVersion(versionRoot) {
  const metadataPath = join(versionRoot, "install.json");
  const metadataStat = lstatSync(metadataPath);
  if (
    metadataStat.isSymbolicLink() ||
    !metadataStat.isFile() ||
    metadataStat.size < 1 ||
    metadataStat.size > LEGACY_METADATA_LIMIT_BYTES
  ) {
    return false;
  }
  const metadata = JSON.parse(readFileSync(metadataPath, "utf8"));
  const commandPath = join(versionRoot, "bin", COMMAND);
  const scriptPath = join(versionRoot, "bin", COMMAND_SCRIPT);
  const commonIdentity =
    metadata?.schemaVersion === 2 &&
    typeof metadata.packageVersion === "string" &&
    /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/.test(metadata.buildId) &&
    /^[a-f0-9]{64}$/.test(metadata.sourceDigest) &&
    metadata.buildId ===
      `${metadata.packageVersion}+${metadata.sourceDigest.slice(0, 16)}` &&
    basename(versionRoot) === metadata.buildId &&
    metadata.command === COMMAND &&
    JSON.stringify(metadata.compatibilityCommands) ===
      JSON.stringify(COMPATIBILITY_COMMANDS) &&
    COMPATIBILITY_COMMANDS.every((name) => {
      const alias = join(versionRoot, "bin", name);
      return lstatSync(alias).isSymbolicLink() && readlinkSync(alias) === COMMAND;
    });
  if (!commonIdentity) return false;
  // The original schema-2 CLI was a standalone script, before companions and
  // bundle identities existed. This establishes replacement ownership only;
  // incoming payloads must still satisfy the current verified bundle contract.
  if (metadata.bundle === undefined && metadata.controlPlaneCommand === undefined) {
    const command = lstatSync(commandPath);
    return !command.isSymbolicLink() && command.isFile() && (command.mode & 0o111) !== 0;
  }
  return (
    metadata.controlPlaneCommand === CONTROL_PLANE_COMMAND &&
    metadata.bundle?.schemaVersion === 1 &&
    /^[a-f0-9]{64}$/.test(metadata.bundle.controlPlane?.digest) &&
    /^[a-f0-9]{64}$/.test(metadata.bundle.orchestration?.digest) &&
    lstatSync(commandPath).isSymbolicLink() &&
    readlinkSync(commandPath) === COMMAND_SCRIPT &&
    lstatSync(scriptPath).isFile() &&
    !lstatSync(scriptPath).isSymbolicLink()
  );
}

/** An installed version's metadata, once its bytes are the ones Dure installed
 * there. Throws for anything else, such as a changed file or a foreign folder. */
export function ownedVersionMetadata(versionRoot) {
  return schemaTwoVersionOwnedByDure(versionRoot)
    ? JSON.parse(readFileSync(join(versionRoot, "install.json"), "utf8"))
    : validateOwnedVersion(versionRoot).metadata;
}

function verifiedLegacyCommand(commandPath, canonicalInstallRoot) {
  if (!pathExists(commandPath) || !lstatSync(commandPath).isSymbolicLink()) {
    return false;
  }
  try {
    const target = realpathSync(commandPath);
    if (![COMMAND, COMMAND_SCRIPT].includes(basename(target))) return false;
    const versionRoot = dirname(dirname(target));
    if (
      dirname(versionRoot) !== join(canonicalInstallRoot, "versions") ||
      target !== join(versionRoot, "bin", basename(target))
    ) {
      return false;
    }
    ownedVersionMetadata(versionRoot);
    return true;
  } catch {
    return false;
  }
}

function commandUsesLauncher(commandPath, launcherPath) {
  if (
    !pathExists(commandPath) ||
    !pathExists(launcherPath) ||
    !lstatSync(commandPath).isSymbolicLink()
  ) {
    return false;
  }
  try {
    return realpathSync(commandPath) === realpathSync(launcherPath);
  } catch {
    return false;
  }
}

// The same build can arrive first in an unsigned desktop bundle, then in
// a signed backend archive. Refresh only the detached signature, and only
// for the exact same manifest. An unsigned bundle leaves a signature intact.
function refreshInstallSignature(source, installed, installRoot) {
  if (source === installed) return;
  const from = join(source, INSTALL_SIGNATURE);
  const stat = lstatSync(from, { throwIfNoEntry: false });
  if (!stat?.isFile() || executableBits(stat.mode) || stat.size > 4096) return;
  if (!readFileSync(join(source, "install.json")).equals(readFileSync(join(installed, "install.json")))) return;
  const target = join(installed, INSTALL_SIGNATURE);
  const current = lstatSync(target, { throwIfNoEntry: false });
  if (current?.isFile() && current.size === stat.size && readFileSync(target).equals(readFileSync(from))) return;
  const scratch = mkdtempSync(join(installRoot, ".install-"));
  try {
    const staged = join(scratch, INSTALL_SIGNATURE);
    copyFileSync(from, staged, constants.COPYFILE_EXCL);
    chmodSync(staged, 0o644);
    renameSync(staged, target);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function channelCommandIsCurrent(prepared, canonicalInstallRoot, launcherPath) {
  const command = join(canonicalInstallRoot, "bin", COMMAND_FILE);
  if (!WINDOWS) return commandUsesLauncher(command, launcherPath);
  return (
    pathExists(command) &&
    readFileSync(command).equals(readFileSync(join(prepared.source, "bin", COMMAND_FILE)))
  );
}

function installLauncher(prepared, canonicalInstallRoot) {
  const launcherDirectory = join(canonicalInstallRoot, "launcher");
  mkdirSync(launcherDirectory, { recursive: true });
  if (lstatSync(launcherDirectory).isSymbolicLink()) {
    throw new Error("refusing unsafe Dure CLI launcher directory");
  }
  const source = join(
    prepared.source,
    "bin",
    "lib",
    "dure-cli-channel-launcher.mjs",
  );
  const launcherPath = join(launcherDirectory, "dure.mjs");
  if (pathExists(launcherPath) && lstatSync(launcherPath).isDirectory()) {
    throw new Error("refusing unsafe Dure CLI launcher");
  }
  const temporaryLauncher = join(
    launcherDirectory,
    `.dure-launcher-${process.pid}.tmp`,
  );
  rmSync(temporaryLauncher, { force: true });
  copyFileSync(source, temporaryLauncher);
  chmodSync(temporaryLauncher, 0o755);
  moveInstalled(temporaryLauncher, launcherPath);
  return launcherPath;
}

function installChannelCommand(prepared, canonicalInstallRoot, launcherPath) {
  const directory = join(canonicalInstallRoot, "bin");
  mkdirSync(directory, { recursive: true });
  if (lstatSync(directory).isSymbolicLink()) {
    throw new Error("refusing unsafe Dure CLI channel command directory");
  }
  if (WINDOWS) {
    installProgram(join(prepared.source, "bin", COMMAND_FILE), join(directory, COMMAND_FILE));
    return;
  }
  const commandPath = join(directory, COMMAND);
  if (pathExists(commandPath) && !lstatSync(commandPath).isSymbolicLink()) {
    throw new Error("refusing unsafe Dure CLI channel command");
  }
  replaceSymlink(launcherPath, commandPath);
}

function prepareInstallLocations(installRoot, commandDirectory, lockWaitMs) {
  if (!Number.isInteger(lockWaitMs) || lockWaitMs < 0 || lockWaitMs > 60_000) {
    throw new Error("Dure CLI install lock wait must be 0..60000 milliseconds");
  }
  mkdirSync(installRoot, { recursive: true });
  mkdirSync(commandDirectory, { recursive: true });
  return {
    installRoot: realpathSync(installRoot),
    commandDirectory: realpathSync(commandDirectory),
  };
}

export function promoteDureCli({
  sourceVersionDirectory,
  reconcileManaged = false,
  installRoot = process.env.DURE_CLI_INSTALL_ROOT ||
    join(homedir(), ".local", "share", "hebbian-ide-cli"),
  commandDirectory = process.env.DURE_CLI_INSTALL_DIR || defaultCommandDirectory(installRoot),
  lockWaitMs = 15_000,
}) {
  const prepared = validatePreparedVersion(sourceVersionDirectory);
  const {
    installRoot: canonicalInstallRoot,
    commandDirectory: canonicalCommandDirectory,
  } = prepareInstallLocations(installRoot, commandDirectory, lockWaitMs);
  if (WINDOWS && canonicalCommandDirectory !== join(canonicalInstallRoot, "bin")) {
    throw new Error("on Windows the Dure CLI's command directory is the installation's own bin");
  }
  const versionsDirectory = join(canonicalInstallRoot, "versions");
  mkdirSync(versionsDirectory, { recursive: true });
  if (lstatSync(versionsDirectory).isSymbolicLink()) {
    throw new Error("refusing unsafe Dure CLI versions directory");
  }

  const lock = acquireDureCliMutationLock(canonicalInstallRoot, lockWaitMs);

  let temporaryRoot;
  try {
    const current = join(canonicalInstallRoot, "current");
    restoreFolderPointer(current);
    if (reconcileManaged) {
      if (pathExists(current)) {
        const source = realpathSync(current);
        if (dirname(source) !== versionsDirectory) {
          throw new Error("Dure CLI current pointer escaped immutable versions");
        }
        const installed = { source, metadata: ownedVersionMetadata(source) };
        // Startup reconciliation is automatic. A backup app must not roll
        // the shared command and launcher back to an older release or backend.
        // Compare under the same mutation lock that protects promotion.
        const order = comparePackageVersions(prepared.metadata.packageVersion, installed.metadata.packageVersion);
        const incomingSequence = buildSequence(prepared.metadata.bundle.controlPlane?.buildId);
        const installedSequence = buildSequence(installed.metadata.bundle?.controlPlane?.buildId);
        if (order === null) {
          throw new Error("automatic Dure CLI update refused: package versions cannot be compared");
        }
        if (order < 0 || (installedSequence !== null &&
            (incomingSequence === null || incomingSequence < installedSequence))) {
          throw new Error("automatic Dure CLI downgrade refused: open the current Dure app instead of an older copy");
        }
        const launcher = join(canonicalInstallRoot, "launcher", "dure.mjs");
        const sourceLauncher = join(prepared.source, "bin", "lib", "dure-cli-channel-launcher.mjs");
        if (
          JSON.stringify(installed.metadata) === JSON.stringify(prepared.metadata) &&
          channelCommandIsCurrent(prepared, canonicalInstallRoot, launcher) &&
          readFileSync(launcher).equals(readFileSync(sourceLauncher))
        ) {
          refreshInstallSignature(prepared.source, installed.source, canonicalInstallRoot);
          return {
            schemaVersion: 1,
            status: "current",
            buildId: installed.metadata.buildId,
          };
        }
      } else if (
        readdirSync(versionsDirectory).length !== 0 ||
        readdirSync(canonicalCommandDirectory).length !== 0 ||
        pathExists(join(canonicalInstallRoot, "launcher"))
      ) {
        throw new Error("refusing to bootstrap over an incomplete Dure CLI install");
      }
    }
    const versionDirectory = join(versionsDirectory, prepared.metadata.buildId);
    if (pathExists(versionDirectory)) {
      let installed;
      let installedError;
      try {
        installed = validatePreparedVersion(versionDirectory);
      } catch (error) {
        installedError = error;
      }
      if (
        !installed ||
        JSON.stringify(installed.metadata) !== JSON.stringify(prepared.metadata)
      ) {
        throw new Error(
          `refusing to replace immutable Dure CLI build ${prepared.metadata.buildId}`,
          { cause: installedError },
        );
      }
      // One installed before its modes were settled is repaired in place.
      settleInstalledModes(versionDirectory);
      refreshInstallSignature(prepared.source, installed.source, canonicalInstallRoot);
    } else {
      temporaryRoot = mkdtempSync(join(canonicalInstallRoot, ".install-"));
      const stagedVersion = join(temporaryRoot, prepared.metadata.buildId);
      cpSync(prepared.source, stagedVersion, {
        recursive: true,
        verbatimSymlinks: true,
      });
      settleInstalledModes(stagedVersion, prepared.source);
      moveInstalled(stagedVersion, versionDirectory);
      rmdirSync(temporaryRoot);
      temporaryRoot = undefined;
    }

    for (const command of WINDOWS ? [] : DURE_CLI_COMMANDS) {
      const commandPath = join(canonicalCommandDirectory, command);
      if (!existsSync(commandPath) || lstatSync(commandPath).isSymbolicLink()) continue;
      const rollbackRoot = join(canonicalInstallRoot, "rollback");
      if (pathExists(rollbackRoot) && lstatSync(rollbackRoot).isSymbolicLink()) {
        throw new Error("refusing unsafe Dure CLI rollback directory");
      }
      const rollbackDirectory = join(rollbackRoot, "pre-versioned", "bin");
      mkdirSync(rollbackDirectory, { recursive: true });
      const rollbackCommand = join(rollbackDirectory, command);
      if (pathExists(rollbackCommand) && lstatSync(rollbackCommand).isSymbolicLink()) {
        throw new Error("refusing unsafe Dure CLI rollback command");
      }
      if (!pathExists(rollbackCommand)) {
        copyFileSync(commandPath, rollbackCommand);
        chmodSync(rollbackCommand, 0o755);
      }
    }

    pointAtFolder(`versions/${prepared.metadata.buildId}`, current);
    const launcherPath = installLauncher(prepared, canonicalInstallRoot);
    installChannelCommand(prepared, canonicalInstallRoot, launcherPath);
    for (const command of WINDOWS ? [] : DURE_CLI_COMMANDS) {
      const target =
        command !== CONTROL_PLANE_COMMAND
          ? launcherPath
          : join(canonicalInstallRoot, "current", "bin", command);
      replaceSymlink(
        target,
        join(canonicalCommandDirectory, command),
      );
    }
    return {
      schemaVersion: 1,
      buildId: prepared.metadata.buildId,
      digest: prepared.metadata.sourceDigest,
      bundle: prepared.metadata.bundle,
      installRoot: canonicalInstallRoot,
      commandDirectory: canonicalCommandDirectory,
      command: join(canonicalCommandDirectory, COMMAND_FILE),
    };
  } finally {
    if (temporaryRoot) rmSync(temporaryRoot, { recursive: true, force: true });
    releaseDureCliMutationLock(lock);
  }
}

export function reconcileDureCliLauncher({
  sourceVersionDirectory,
  installRoot = join(homedir(), ".local", "share", "hebbian-ide-cli"),
  commandDirectory = join(homedir(), ".local", "bin"),
  lockWaitMs = 15_000,
}) {
  const prepared = validatePreparedVersion(sourceVersionDirectory);
  // On Windows the promotion itself installs the one command there is.
  if (WINDOWS || !pathExists(installRoot) || !pathExists(commandDirectory)) {
    return {
      schemaVersion: 1,
      status: "unmanaged",
      command: join(commandDirectory, COMMAND_FILE),
    };
  }
  const {
    installRoot: canonicalInstallRoot,
    commandDirectory: canonicalCommandDirectory,
  } = prepareInstallLocations(installRoot, commandDirectory, lockWaitMs);
  const commandPath = join(canonicalCommandDirectory, COMMAND);
  const launcherPath = join(canonicalInstallRoot, "launcher", "dure.mjs");
  const lock = acquireDureCliMutationLock(canonicalInstallRoot, lockWaitMs);
  try {
    const current = commandUsesLauncher(commandPath, launcherPath);
    if (!current && !verifiedLegacyCommand(commandPath, canonicalInstallRoot)) {
      return { schemaVersion: 1, status: "unmanaged", command: commandPath };
    }
    // Reconcile the global command, not its selected stable payload. A dev
    // installation must not give the stable bootstrap another bundle's bytes.
    const currentVersion = realpathSync(join(canonicalInstallRoot, "current"));
    if (
      dirname(currentVersion) !==
      realpathSync(join(canonicalInstallRoot, "versions"))
    ) {
      throw new Error("Dure CLI current pointer escaped immutable versions");
    }
    const launcherSource = schemaTwoVersionOwnedByDure(currentVersion)
      ? prepared
      : validateOwnedVersion(currentVersion);
    const installedLauncher = installLauncher(
      launcherSource,
      canonicalInstallRoot,
    );
    installChannelCommand(launcherSource, canonicalInstallRoot, installedLauncher);
    if (!current) replaceSymlink(installedLauncher, commandPath);
    for (const command of COMPATIBILITY_COMMANDS) {
      const compatibilityPath = join(canonicalCommandDirectory, command);
      if (verifiedLegacyCommand(compatibilityPath, canonicalInstallRoot)) {
        replaceSymlink(installedLauncher, compatibilityPath);
      }
    }
    return {
      schemaVersion: 1,
      status: current ? "current" : "repaired",
      command: commandPath,
    };
  } finally {
    releaseDureCliMutationLock(lock);
  }
}

export function promoteRunningDureCli(cliScriptPath) {
  const sourceCommand = realpathSync(cliScriptPath);
  const sourceVersionDirectory = dirname(dirname(sourceCommand));
  if (parseMetadata(sourceVersionDirectory).bundle.app.channel !== "stable") {
    throw new Error(
      "a development-channel CLI cannot replace the stable global install",
    );
  }
  return promoteDureCli({
    sourceVersionDirectory,
  });
}
