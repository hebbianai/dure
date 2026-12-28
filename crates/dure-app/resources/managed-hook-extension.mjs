import fs from "node:fs";
import path from "node:path";

// Dure's Rust launcher checks the channel folder's Windows ACL before
// starting Node. uid and mode describe access only on Unix.
function unsafePermissions(stat, mask) {
  return process.platform !== "win32" && (stat.uid !== process.getuid() || (stat.mode & mask) !== 0);
}

// cmd looks for a program in the project's folder first. This stops it there,
// for the hook alone: the agent's own commands may count on that search.
// PowerShell and bash never look there.
export const windowsHookEnvironment = { NoDefaultCurrentDirectoryInExePath: "1" };

// The three shells all pass this one quoted argument literally. Dure's launcher
// sees to a node.exe on PATH. Restore argv[1] so the module's normal entry
// point reads the hook's stdin.
export function windowsHookCommand(variable) {
  return `node.exe -e "const p=process.env.${variable};if(p){process.argv[1]=p;import(require('node:url').pathToFileURL(p).href)}else process.stdout.write('{}')"`;
}

function ownedDirectory(directory, privateMode = false) {
  const stat = fs.lstatSync(directory);
  if (!stat.isDirectory() || unsafePermissions(stat, privateMode ? 0o077 : 0o022)) {
    throw new Error("Provider extension directory must be owned and not writable by other users");
  }
}

/** The published tree holds exactly `files`, private to its owner. */
function verifyExtension(directory, files) {
  // Manifest keys always use forward slashes, including on Windows.
  const listed = new Set(Object.keys(files));
  const folders = new Set(Object.keys(files).flatMap((file) => {
    const parents = [];
    for (let parent = path.posix.dirname(file); parent !== "."; parent = path.posix.dirname(parent)) parents.push(parent);
    return parents;
  }));
  const visit = (relative) => {
    ownedDirectory(path.join(directory, relative), true);
    for (const name of fs.readdirSync(path.join(directory, relative))) {
      const entry = relative ? path.posix.join(relative, name) : name;
      const stat = fs.lstatSync(path.join(directory, entry));
      if (stat.isDirectory() && folders.has(entry)) visit(entry);
      else if (stat.isDirectory() || !listed.delete(entry)) {
        throw new Error("Existing Dure provider extension contains unrecognized files");
      }
      else if (!stat.isFile() || unsafePermissions(stat, 0o077)
        || fs.readFileSync(path.join(directory, entry), "utf8") !== files[entry]) {
        throw new Error("Existing Dure provider extension differs; refusing to overwrite it");
      }
    }
  };
  visit("");
  if (listed.size > 0) throw new Error("Existing Dure provider extension differs; refusing to overwrite it");
}

/** Publish `files` as the provider extension `name` inside `extensions`, the
 * absolute directory the provider loads its extensions or plugins from,
 * once; afterwards only verify that it is still Dure's. A version's files
 * never change: different files take a new name. */
export function prepareHookExtension(directory, extensions, files, name = "dure-lifecycle-v1") {
  ownedDirectory(directory, true);
  if (!path.isAbsolute(extensions)) throw new Error("Provider extension directory must be absolute");
  const parent = path.dirname(extensions);
  fs.mkdirSync(parent, { recursive: true, mode: 0o700 });
  ownedDirectory(parent);
  fs.mkdirSync(extensions, { recursive: true, mode: 0o700 });
  ownedDirectory(extensions);
  const destination = path.join(extensions, name);
  if (!fs.lstatSync(destination, { throwIfNoEntry: false })) {
    // Build outside the scanned extensions directory and publish a complete tree.
    const pending = fs.mkdtempSync(path.join(parent, ".dure-lifecycle-"));
    try {
      for (const [relative, contents] of Object.entries(files)) {
        fs.mkdirSync(path.dirname(path.join(pending, relative)), { recursive: true, mode: 0o700 });
        fs.writeFileSync(path.join(pending, relative), contents, { mode: 0o600, flag: "wx" });
      }
      try { fs.renameSync(pending, destination); }
      catch (error) {
        // Another launch published it meanwhile, which Windows calls EPERM.
        if (!["EEXIST", "ENOTEMPTY"].includes(error.code)
          && !(error.code === "EPERM" && fs.existsSync(destination))) throw error;
      }
    } finally { fs.rmSync(pending, { recursive: true, force: true }); }
  }
  verifyExtension(destination, files);
}

/** Take the provider extension `name` out of `extensions` when it holds
 * exactly `files`, as Dure published them, and say whether it did. An
 * extension that differs, or one Dure cannot inspect, stays as it is. */
export function removeHookExtension(extensions, name, files) {
  if (!path.isAbsolute(extensions)) throw new Error("Provider extension directory must be absolute");
  const destination = path.join(extensions, name);
  if (!fs.lstatSync(destination, { throwIfNoEntry: false })) return false;
  ownedDirectory(extensions);
  // Move it out of the scanned directory first, into a folder only this user
  // can open, so what is checked is exactly what is deleted.
  const staging = fs.mkdtempSync(path.join(path.dirname(extensions), ".dure-lifecycle-removed-"));
  const staged = path.join(staging, name);
  let matches = false;
  try {
    fs.renameSync(destination, staged);
    try {
      verifyExtension(staged, files);
      matches = true;
    } catch {
      // Not Dure's: it goes back where it was.
      fs.renameSync(staged, destination);
    }
  } finally {
    // Only an empty folder, or Dure's own files, are left to delete here.
    if (matches || fs.readdirSync(staging).length === 0) fs.rmSync(staging, { recursive: true, force: true });
  }
  return matches;
}
