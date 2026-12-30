import { createHash } from "node:crypto";
import {
  chmodSync,
  closeSync,
  constants as fsConstants,
  fstatSync,
  lstatSync,
  mkdtempSync,
  openSync,
  readSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, isAbsolute, join } from "node:path";
import { TextDecoder } from "node:util";
import { pathInClosedHome } from "./app-control-location.mjs";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { pinnedHostKeys, pinsAKey } from "./backend-ssh-options.mjs";
import { ROUTE_REPORT_FILE } from "./backend-ssh-route-command.mjs";
import { BackendTransportError, saysWhatToDo } from "./backend-transport-error.mjs";
import { readVerifiedOwnerBytes } from "./fd-verified-read.mjs";
import { realPath } from "./owner-file.mjs";
import { beforeSignalEnds } from "./process-interrupt.mjs";

const MAX_PATH_BYTES = 1024;
const MAX_MATERIAL_BYTES = 1024 * 1024;
const WINDOWS = process.platform === "win32";

function unavailable() {
  throw new BackendTransportError("backend_transport_reference_unavailable");
}

function sameSnapshot(left, right) {
  return (
    left.dev === right.dev &&
    left.ino === right.ino &&
    left.size === right.size &&
    left.mtimeNs === right.mtimeNs &&
    left.ctimeNs === right.ctimeNs
  );
}

function currentUserOwns(stat) {
  return (
    typeof process.getuid !== "function" ||
    stat.uid === BigInt(process.getuid())
  );
}

function assertOwnerOnlyRegular(stat, maximumBytes) {
  if (
    !stat.isFile() ||
    stat.isSymbolicLink() ||
    stat.size < 1n ||
    stat.size > BigInt(maximumBytes) ||
    (stat.mode & 0o077n) !== 0n ||
    !currentUserOwns(stat)
  )
    unavailable();
}

function closeDescriptor(descriptor) {
  if (descriptor === undefined) return;
  try {
    closeSync(descriptor);
  } catch {
    unavailable();
  }
}

function openOwnerOnlyRegular(filePath, maximumBytes) {
  let descriptor;
  try {
    const pathStat = lstatSync(filePath, { bigint: true });
    assertOwnerOnlyRegular(pathStat, maximumBytes);
    if (
      !Number.isSafeInteger(fsConstants.O_NOFOLLOW) ||
      fsConstants.O_NOFOLLOW <= 0
    )
      unavailable();
    descriptor = openSync(
      filePath,
      fsConstants.O_RDONLY |
        (fsConstants.O_CLOEXEC ?? 0) |
        fsConstants.O_NOFOLLOW,
    );
    const snapshot = fstatSync(descriptor, { bigint: true });
    assertOwnerOnlyRegular(snapshot, maximumBytes);
    if (!sameSnapshot(pathStat, snapshot)) unavailable();
    return { descriptor, snapshot };
  } catch {
    closeDescriptor(descriptor);
    unavailable();
  }
}

/** Windows has no mode to read: the reader proves a plain file with one name
 * that didn't change. `requireTrusted` answers for the files Dure trusts a
 * server by, and ssh itself for the person's key. */
function readWindowsRegular(filePath, maximumBytes, selected) {
  let source;
  try {
    source = readVerifiedOwnerBytes(filePath, maximumBytes, { refuse: unavailable });
    const digest = createHash("sha256").update(source).digest("hex");
    if (selected && digest !== selected.digest) unavailable();
    return { source, digest };
  } catch {
    source?.fill(0);
    unavailable();
  }
}

/** The catalogs and the pinned host keys say which server is the right one.
 * On Unix each file's owner and mode vouch for it; on Windows the closed Dure
 * home it must be in. Gives the path to read it at. */
function requireTrusted(path, environment) {
  if (!WINDOWS) return path;
  // Its folders may be links, the file itself may not, as on Unix.
  if (lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink() !== false) unavailable();
  const inside = pathInClosedHome(path, environment);
  if (inside === undefined) {
    throw new BackendTransportError("backend_transport_trust_outside_home", { details: { context: path } });
  }
  return inside;
}

function readOwnerOnlyRegular(filePath, maximumBytes, selected) {
  if (WINDOWS) return readWindowsRegular(filePath, maximumBytes, selected);
  let opened;
  let buffer;
  try {
    opened = openOwnerOnlyRegular(filePath, maximumBytes);
    if (selected && !sameSnapshot(selected.snapshot, opened.snapshot))
      unavailable();
    buffer = Buffer.alloc(Number(opened.snapshot.size) + 1);
    let offset = 0;
    while (offset < buffer.length) {
      const count = readSync(
        opened.descriptor,
        buffer,
        offset,
        buffer.length - offset,
        null,
      );
      if (count === 0) break;
      offset += count;
    }
    const after = fstatSync(opened.descriptor, { bigint: true });
    const finalPath = lstatSync(filePath, { bigint: true });
    assertOwnerOnlyRegular(after, maximumBytes);
    assertOwnerOnlyRegular(finalPath, maximumBytes);
    if (
      offset !== Number(opened.snapshot.size) ||
      !sameSnapshot(opened.snapshot, after) ||
      !sameSnapshot(after, finalPath)
    )
      unavailable();
    const source = buffer.subarray(0, offset);
    const digest = createHash("sha256").update(source).digest("hex");
    if (selected && digest !== selected.digest) unavailable();
    return { source, snapshot: after, digest };
  } catch {
    buffer?.fill(0);
    unavailable();
  } finally {
    closeDescriptor(opened?.descriptor);
  }
}

export function readBackendSshCatalog(filePath, maximumBytes, environment = process.env) {
  let read;
  try {
    try {
      lstatSync(filePath);
    } catch (error) {
      if (error?.code === "ENOENT") return null;
      unavailable();
    }
    read = readOwnerOnlyRegular(requireTrusted(filePath, environment), maximumBytes);
    return new TextDecoder("utf-8", { fatal: true }).decode(read.source);
  } catch (error) {
    if (saysWhatToDo(error)) throw error;
    unavailable();
  } finally {
    read?.source.fill(0);
  }
}

function assertMaterialPath(path) {
  if (
    typeof path !== "string" ||
    !isAbsolute(path) ||
    Buffer.byteLength(path, "utf8") > MAX_PATH_BYTES ||
    /[\u0000-\u001f\u007f]/.test(path)
  )
    unavailable();
}

export function selectBackendSshMaterial(path) {
  assertMaterialPath(path);
  const { source, snapshot, digest } = readOwnerOnlyRegular(
    path,
    MAX_MATERIAL_BYTES,
  );
  source.fill(0);
  return Object.freeze({ path, snapshot, digest });
}

/** A known_hosts file as `selectBackendSshMaterial` selects a key. */
export function selectKnownHosts(path, environment = process.env) {
  assertMaterialPath(path);
  return selectBackendSshMaterial(requireTrusted(path, environment));
}

/**
 * A profile's pinned copy of host keys, selected as other material is. One
 * that is gone, or pins no key, throws what `notPinned()` throws instead: Dure
 * stopped trusting every key it held, or it was taken away (#2232).
 */
export function selectPinnedKnownHosts(path, notPinned, environment = process.env) {
  assertMaterialPath(path);
  try {
    lstatSync(path);
  } catch (error) {
    if (error?.code === "ENOENT") notPinned();
    unavailable();
  }
  const trusted = requireTrusted(path, environment);
  const { source, snapshot, digest } = readOwnerOnlyRegular(
    trusted,
    MAX_MATERIAL_BYTES,
  );
  const pins = pinsAKey(source);
  const hostKeys = pinnedHostKeys(source);
  source.fill(0);
  if (!pins) notPinned();
  return Object.freeze({ path: trusted, snapshot, digest, hostKeys });
}

// The folders this process's connections hold, removed however it ends.
const held = new Set();
let stopListening;

// A scanner on Windows may hold a file for a moment.
export const removeFolder = (root) => rmSync(root, { recursive: true, force: true, maxRetries: WINDOWS ? 5 : 0 });

function removeHeld() {
  for (const root of held) {
    try {
      removeFolder(root);
    } catch {}
  }
  held.clear();
}

function hold(root) {
  if (held.size === 0) {
    process.on("exit", removeHeld);
    stopListening = beforeSignalEnds(removeHeld);
  }
  held.add(root);
}

function release(root) {
  if (!held.delete(root) || held.size > 0) return;
  process.off("exit", removeHeld);
  stopListening();
}

/** The path of the key file `material` was selected as, with every link on
 * the way resolved once, after a check that it is still exactly that file. A
 * path that is itself a link is refused, as when it was selected. */
function checkedIdentity(material) {
  if (lstatSync(material.path).isSymbolicLink()) unavailable();
  const path = WINDOWS ? realPath(material.path) : realpathSync(material.path);
  assertMaterialPath(path);
  readOwnerOnlyRegular(path, MAX_MATERIAL_BYTES, material).source.fill(0);
  return path;
}

/**
 * What one `ssh` is started with, under plain names in a folder of its own: a
 * copy of the pinned host keys, and a link to the profile's key file
 * (`identityFile`), which `ssh` follows. `identityPath` is the key file itself,
 * for a program that opens it without following links. A connection owns its
 * folder until its child has terminated. On Windows, where an ordinary account
 * can't make a link, `identityFile` is the key file itself too.
 */
export function pinBackendSshMaterial({ identityFile, ...copied }, environment = process.env) {
  const sources = [];
  let root;
  let disposed = false;
  const dispose = () => {
    if (disposed || root === undefined) return;
    try {
      removeFolder(root);
    } catch {
      unavailable();
    }
    release(root);
    disposed = true;
  };
  try {
    for (const [name, material] of Object.entries(copied)) {
      const { source } = readOwnerOnlyRegular(
        material.path,
        MAX_MATERIAL_BYTES,
        material,
      );
      sources.push([name, source]);
    }
    const identityPath = identityFile && checkedIdentity(identityFile);
    // Like the Rust adapter, use a fixed parent so SSH option paths have no
    // environment-controlled whitespace or option expansion characters.
    // Windows has no such folder: the copy goes into the Dure home, whose
    // access list it inherits.
    root = mkdtempSync(
      WINDOWS
        ? join(dirname(resolveBackendProfilesPath({ environment })), ".backend-ssh-material-")
        : "/tmp/dure-ssh-material-",
    );
    hold(root);
    if (WINDOWS) requireTrusted(root, environment);
    else {
      chmodSync(root, 0o700);
      const metadata = lstatSync(root, { bigint: true });
      if (
        !metadata.isDirectory() ||
        !currentUserOwns(metadata) ||
        (metadata.mode & 0o777n) !== 0o700n
      )
        unavailable();
    }
    const paths = {};
    for (const [name, source] of sources) {
      const path = join(root, name);
      writeFileSync(path, source, { mode: 0o600, flag: "wx" });
      chmodSync(path, 0o600);
      paths[name] = path;
    }
    if (identityPath) {
      paths.identityFile = WINDOWS ? identityPath : join(root, "identityFile");
      if (!WINDOWS) symlinkSync(identityPath, paths.identityFile);
      paths.identityPath = identityPath;
    }
    // Where the route command of a profile that follows an SSH config alias
    // reports a refusal: in this call's own folder, gone with it.
    return Object.freeze({ ...paths, routeReport: join(root, ROUTE_REPORT_FILE), dispose });
  } catch {
    dispose();
    unavailable();
  } finally {
    for (const [, source] of sources) source.fill(0);
  }
}
