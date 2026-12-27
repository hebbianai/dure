#!/usr/bin/env node

// Moves Linux packages from the Tauri bundle into a release, by exact name.
//
//   finish <bundle-root> <x86_64|aarch64>
//     After `tauri build`, complete both packages and check them:
//     - AppImage: linuxdeploy sets an rpath on every ELF file in the AppDir,
//       which breaks the static-PIE musl Hmux sidecars, SSH host runtimes and
//       checkout helper (they crash on start). Put their exact source bytes
//       back and add the staged Dure CLI payload, repack the AppDir once with
//       the same AppImage output plugin Tauri used, and check the repacked
//       image holds those bytes and that payload. A finish that stopped
//       part way leaves the AppDir edited beside Tauri's image: finishing or
//       collecting that bundle is refused until `tauri build` writes it again.
//     - Debian package: add the staged Dure CLI payload through dpkg-deb, and
//       make usr/bin/hmux and hmux-runtime links to its copy of them (#4117).
//       An AppImage needs no links: its file system stores equal files once.
//     - Both packages: every entry is packed with the packaged modes (0755
//       for directories and executables, 0644 for data), and each finished
//       package is checked to carry no entry with group or other write access.
//     - Backend payload: the staged Dure CLI payload alone, as a gzip tar in
//       <bundle-root>/backend, which `dure backend install` sends to a Linux
//       host in place of the whole Debian package. Written anew on every run
//       and checked to unpack to exactly that payload before it replaces the
//       previous one.
//     Tauri's own copies cannot carry the payload: its Debian archive writer
//     follows symbolic links (and fails on a linked directory), and linuxdeploy
//     would rewrite the payload's executables. The payload goes to the app's
//     resource directory, usr/lib/<product>/resources/dure-cli, where a stable
//     build bootstraps the Dure CLI and its backend from at startup.
//   collect <bundle-root> <x86_64|aarch64> <new-output-directory>
//     On the packaging host: take exactly the AppImage, Debian package and
//     backend payload written for this version and architecture.
//   sign <package-directory> <new-output-directory>
//     On the signing host: check that exactly this version's packages and
//     backend payloads (or, from a source before them, the packages alone)
//     arrived as regular nonempty files, then sign every one
//     with the updater key from the environment through the pinned Tauri CLI,
//     check each signature against this commit's updater public key and write
//     them plus signatures. Key material only ever reaches the Tauri CLI's
//     environment.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { LINUX_UPDATER_PACKAGES } from "./lib/release-feed.mjs";
import { writeGzipTar } from "./lib/gzip-tar.mjs";
import {
  LINUX_BACKEND_PAYLOAD_ROOT,
  LINUX_BACKEND_PAYLOADS,
  linuxReleaseAssetNames,
  verifyUpdaterSignature,
  withBackendPayloads,
} from "./lib/public-release-contract.mjs";

/** Where the bundle root keeps each format, and its file name's ending. */
const FORMATS = Object.freeze({
  appimage: { directory: "appimage", extension: ".AppImage" },
  deb: { directory: "deb", extension: ".deb" },
  backend: { directory: "backend", extension: ".tar.gz" },
});

function readConfig(root) {
  return JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"));
}

/** This version's packages and, unless `backend` is false, its backend
 * payloads, of one architecture or all. */
const packagesFor = (version, arch, { backend = true } = {}) => [
  ...LINUX_UPDATER_PACKAGES.map((entry) => ({ ...entry, format: entry.platform.split("-").at(-1) })),
  ...(backend ? LINUX_BACKEND_PAYLOADS : []).map((entry) => ({ ...entry, format: "backend" })),
].filter((entry) => !arch || entry.arch === arch).map((entry) => ({ ...entry, name: entry.file(version) }));

const ELF_MAGIC = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const isElf = (bytes) => bytes.subarray(0, 4).equals(ELF_MAGIC);
// e_machine of the executables each package architecture runs.
const ELF_MACHINE = { x86_64: 62, aarch64: 183 };

// stage-dure-cli.mjs writes the payload here; the package carries it at the
// same path below the app's resource directory.
const DURE_CLI = `resources/${LINUX_BACKEND_PAYLOAD_ROOT}`;
const DURE_CLI_EXECUTABLES = ["node", "dure-control-plane", "dure-claude-process-relay", "hmux", "hmux-runtime"];

const digest = (algorithm, file) => createHash(algorithm).update(fs.readFileSync(file)).digest("hex");
// The file at one path, as `tauri build` writes it anew: the marker beside it never needs to tell two filesystems apart.
const fileIdentity = (file) => {
  const stat = fs.statSync(file);
  return `${stat.ino}:${stat.size}:${stat.mtimeMs}`;
};

// Finishing edits the AppDir in place, so a finish that stopped leaves an
// AppDir that looks finished beside the image Tauri wrote. From its first
// edit until the finished image replaces Tauri's, this marker names that image.
const FINISH_PENDING = ".finish-pending";
const stoppedFinish = (directory) =>
  `a finish of ${directory} stopped before it wrote the AppImage; run tauri build again, then finish`;

/** A package must be a regular, nonempty file, never a link or a stub. */
function requirePackageFile(file) {
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.size === 0) {
    throw new Error(`Linux package is not a regular nonempty file: ${file}`);
  }
}

// Packages are installed for every user of the machine: whatever umask the
// payload was staged under, directories and executables are 0755, data 0644.
// The CLI's own artifact manifest records only the executable bit.
const packagedMode = (stat) => (stat.isDirectory() || stat.mode & 0o111 ? 0o755 : 0o644);
const actualMode = (stat) => stat.mode & 0o7777;
const GROUP_OR_OTHER_WRITE = 0o022;

/** Visit a tree, itself first and then every entry below it, without
 * following links. A directory is read after its visit, which may chmod it. */
function eachEntry(directory, visit, relative = ".") {
  const file = relative === "." ? directory : path.join(directory, relative);
  const stat = fs.lstatSync(file);
  visit(relative, file, stat);
  if (!stat.isDirectory()) return;
  for (const name of fs.readdirSync(file).sort()) {
    eachEntry(directory, visit, relative === "." ? name : `${relative}/${name}`);
  }
}

/** Give every entry of a package tree its packaged mode. Returns the entries
 * it changed. */
function settlePackagedModes(directory) {
  const settled = [];
  eachEntry(directory, (relative, file, stat) => {
    if (stat.isSymbolicLink() || actualMode(stat) === packagedMode(stat)) return;
    fs.chmodSync(file, packagedMode(stat));
    settled.push(relative);
  });
  return settled;
}

/** Entries of an unpacked tree with group or other write access. */
function writableEntries(directory) {
  const found = [];
  eachEntry(directory, (relative, _file, stat) => {
    if (!stat.isSymbolicLink() && stat.mode & GROUP_OR_OTHER_WRITE) found.push(relative);
  });
  return found;
}

function requireStandardModes(found, what) {
  if (found.length === 0) return;
  const more = found.length > 5 ? ` and ${found.length - 5} more` : "";
  throw new Error(`${what} has entries with group or other write access: ${found.slice(0, 5).join(", ")}${more}`);
}

/** Every entry below a directory, without following links, as comparable lines. */
function treeListing(directory, mode = actualMode) {
  const listing = [];
  const walk = (prefix) => {
    for (const name of fs.readdirSync(path.join(directory, prefix)).sort()) {
      const relative = prefix ? `${prefix}/${name}` : name;
      const file = path.join(directory, relative);
      const stat = fs.lstatSync(file);
      if (stat.isSymbolicLink()) {
        listing.push(`${relative} -> ${fs.readlinkSync(file)}`);
      } else if (stat.isDirectory()) {
        listing.push(`${relative}/ ${mode(stat).toString(8)}`);
        walk(relative);
      } else if (stat.isFile()) {
        listing.push(`${relative} ${mode(stat).toString(8)} ${digest("sha256", file)}`);
      } else {
        throw new Error(`unsupported file type in the Dure CLI payload: ${relative}`);
      }
    }
  };
  walk("");
  return listing;
}

/** Copy a tree with its links verbatim and the packaged modes. */
function copyPackaged(source, target) {
  const stat = fs.lstatSync(source);
  if (stat.isSymbolicLink()) {
    fs.symlinkSync(fs.readlinkSync(source), target);
  } else if (stat.isDirectory()) {
    fs.mkdirSync(target);
    for (const name of fs.readdirSync(source)) copyPackaged(path.join(source, name), path.join(target, name));
    fs.chmodSync(target, packagedMode(stat));
  } else if (stat.isFile()) {
    fs.copyFileSync(source, target, fs.constants.COPYFILE_EXCL);
    fs.chmodSync(target, packagedMode(stat));
  } else {
    throw new Error(`unsupported file type in the Dure CLI payload: ${source}`);
  }
}

const sameListing = (left, right) => JSON.stringify(left) === JSON.stringify(right);
// The AppImage runtime's --appimage-extract creates every directory 0700; the
// image itself keeps the AppDir's modes, which are checked before repacking.
const withoutDirectoryModes = (listing) => listing.map((line) => line.replace(/\/ [0-7]+$/, "/"));

/** The Dure CLI payload staged for this architecture, with its listing. */
export function stagedDureCli(root, arch) {
  const payload = path.join(root, "src-tauri", DURE_CLI);
  const current = path.join(payload, "current");
  if (!fs.lstatSync(current, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error(`the Dure CLI payload is not staged at ${payload} (scripts/stage-dure-cli.mjs)`);
  }
  const version = fs.realpathSync(current);
  if (path.dirname(version) !== path.join(fs.realpathSync(payload), "versions")) {
    throw new Error("the staged Dure CLI payload selects a version outside itself");
  }
  for (const name of DURE_CLI_EXECUTABLES) {
    const bytes = fs.readFileSync(path.join(version, "bin", name));
    if (!isElf(bytes) || bytes.readUInt16LE(18) !== ELF_MACHINE[arch]) {
      throw new Error(`the staged Dure CLI ${name} is not an ${arch} executable`);
    }
  }
  return { payload, buildId: path.basename(version), listing: treeListing(payload, packagedMode) };
}

/** Copy the payload to `target` once; an existing copy must be the same payload. */
function placeDureCli(cli, target) {
  const added = !fs.lstatSync(target, { throwIfNoEntry: false });
  if (added) {
    fs.mkdirSync(path.dirname(target), { recursive: true });
    copyPackaged(cli.payload, target);
  }
  if (!sameListing(treeListing(target), cli.listing)) {
    throw new Error(`${target} holds a different Dure CLI payload`);
  }
  return added;
}

function filesBelow(directory, prefix = "") {
  if (!fs.existsSync(path.join(directory, prefix))) return [];
  return fs.readdirSync(path.join(directory, prefix), { withFileTypes: true }).flatMap((entry) => {
    const relative = path.join(prefix, entry.name);
    if (entry.isDirectory()) return filesBelow(directory, relative);
    return entry.isFile() ? [relative] : [];
  });
}

/** Every executable the bundle copies from the checkout, as [source, AppDir path]. */
function bundledExecutables(root, appDir, product, arch) {
  const suffix = `-${arch}-unknown-linux-gnu`;
  const binaries = path.join(root, "src-tauri/binaries");
  const resources = path.join(root, "src-tauri/resources");
  return [
    // externalBin: binaries/<name>-<target> is installed as usr/bin/<name>.
    ...filesBelow(binaries).filter((name) => name.endsWith(suffix)).map((name) => [
      path.join(binaries, name),
      path.join(appDir, "usr/bin", name.slice(0, -suffix.length)),
    ]),
    // Resources keep their relative path below usr/lib/<product>/resources.
    ...filesBelow(resources).map((relative) => [
      path.join(resources, relative),
      path.join(appDir, "usr/lib", product, "resources", relative),
    ]),
  ].filter(([source, target]) => fs.existsSync(target) && isElf(fs.readFileSync(source)));
}

function appImagePlugin() {
  // tauri-bundler keeps its downloaded AppImage tools in <cache>/tauri.
  const cache = process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache");
  return path.join(cache, "tauri", "linuxdeploy-plugin-appimage.AppImage");
}

function repackAppImage(appDir, output, arch) {
  const plugin = appImagePlugin();
  if (!fs.existsSync(plugin)) throw new Error(`the AppImage output plugin Tauri downloaded is missing: ${plugin}`);
  execFileSync(plugin, ["--appdir", appDir], {
    cwd: path.dirname(output),
    env: { ...process.env, OUTPUT: output, ARCH: arch, APPIMAGE_EXTRACT_AND_RUN: "1" },
    stdio: ["ignore", "inherit", "inherit"],
  });
}

function extractAppImage(image, directory) {
  // Under umask 0 the extracted files keep the image's modes exactly.
  execFileSync("/bin/sh", ["-c", 'umask 0 && exec "$@"', "sh", image, "--appimage-extract"], {
    cwd: directory,
    stdio: "ignore",
  });
  return path.join(directory, "squashfs-root");
}

function assertArchitecture(arch) {
  if (!LINUX_UPDATER_PACKAGES.some((entry) => entry.arch === arch)) {
    throw new Error(`unknown Linux release architecture: ${arch}`);
  }
}

export function finishAppImage({
  root = process.cwd(),
  bundleRoot,
  arch,
  cli,
  repack = repackAppImage,
  extract = extractAppImage,
}) {
  assertArchitecture(arch);
  cli ??= stagedDureCli(root, arch);
  const directory = path.join(bundleRoot, "appimage");
  const appDirs = fs.readdirSync(directory).filter((name) => name.endsWith(".AppDir"));
  const images = fs.readdirSync(directory).filter((name) => name.endsWith(".AppImage"));
  if (appDirs.length !== 1 || images.length !== 1) {
    throw new Error(`expected one AppDir and one AppImage in ${directory}`);
  }
  const appDir = path.join(directory, appDirs[0]);
  const image = path.join(directory, images[0]);
  const pending = path.join(directory, FINISH_PENDING);
  const tauriImage = fileIdentity(image);
  if (fs.existsSync(pending) && fs.readFileSync(pending, "utf8") === tauriImage) throw new Error(stoppedFinish(directory));
  // Written right before each edit, so a refusal that changed nothing leaves none.
  const editing = () => fs.writeFileSync(pending, tauriImage);
  const product = appDirs[0].slice(0, -".AppDir".length);
  const cliTarget = path.join(appDir, "usr/lib", product, DURE_CLI);
  // The payload goes in before the executables are listed, so its own
  // executables are checked in the repacked image like every other one.
  if (!fs.lstatSync(cliTarget, { throwIfNoEntry: false })) editing();
  const addedCli = placeDureCli(cli, cliTarget);
  const executables = bundledExecutables(root, appDir, product, arch);
  if (!executables.some(([, target]) => target === path.join(appDir, "usr/bin/hmux-runtime"))) {
    throw new Error("the AppDir has no bundled hmux-runtime to check");
  }
  const changed = executables.filter(([source, target]) =>
    !fs.readFileSync(source).equals(fs.readFileSync(target)));
  if (changed.length > 0) editing();
  for (const [source, target] of changed) {
    fs.copyFileSync(source, target);
    fs.chmodSync(target, 0o755);
  }
  const restored = changed.map(([, target]) => path.relative(appDir, target)).sort();
  // The image keeps the AppDir's modes; linuxdeploy copies some files with modes no package should carry.
  editing();
  const settledModes = settlePackagedModes(appDir).length;
  if (restored.length === 0 && !addedCli && settledModes === 0) {
    fs.rmSync(pending);
    return { restored, addedDureCli: false, settledModes };
  }
  const repacked = path.join(directory, `.${images[0]}.repacked`);
  fs.rmSync(repacked, { force: true });
  repack(appDir, repacked, arch);
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "dure-appimage-check-"));
  try {
    fs.chmodSync(repacked, 0o755);
    const extracted = extract(repacked, scratch);
    for (const [source, target] of executables) {
      const inside = path.join(extracted, path.relative(appDir, target));
      if (!fs.existsSync(inside) || !fs.readFileSync(source).equals(fs.readFileSync(inside))) {
        throw new Error(`the repacked AppImage changed ${path.relative(appDir, target)}`);
      }
    }
    const extractedCli = path.join(extracted, path.relative(appDir, cliTarget));
    if (!fs.existsSync(extractedCli) || !sameListing(
      withoutDirectoryModes(treeListing(extractedCli)),
      withoutDirectoryModes(cli.listing),
    )) {
      throw new Error("the repacked AppImage does not hold the staged Dure CLI payload");
    }
    // Extraction creates every directory 0700, so this reads the files; the
    // directories were settled in the AppDir the image was packed from.
    requireStandardModes(writableEntries(extracted), "the repacked AppImage");
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
  fs.renameSync(repacked, image);
  fs.rmSync(pending);
  return { restored, addedDureCli: addedCli, settledModes };
}

function dpkgDeb(args) {
  execFileSync("dpkg-deb", args, { stdio: ["ignore", "ignore", "inherit"] });
}

function debContents(deb) {
  return execFileSync("dpkg-deb", ["--contents", deb], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
}

/** Entries a `dpkg-deb --contents` listing gives group or other write access:
 * the modes the archive holds, which an unpacked tree may not show. */
function writableDebEntries(listing) {
  return listing.split("\n").filter(Boolean).flatMap((line) => {
    const entry = line.match(/^([-dhlcbps])([-rwxsStT]{9})\s+\S+\s+\d+\s+\S+\s+\S+\s+(.+)$/);
    if (!entry) throw new Error(`unreadable line in the Debian package listing: ${line}`);
    const [, type, permissions, name] = entry;
    return type !== "l" && (permissions[4] === "w" || permissions[7] === "w") ? [name] : [];
  });
}

/** Replace the Hmux programs in a package tree's usr/bin with links to the
 * payload's copies, which must be the same bytes. Returns the paths and the
 * bytes it freed. */
function linkHmuxPrograms(tree, relativeCli) {
  const linked = { paths: [], bytes: 0 };
  for (const name of ["hmux", "hmux-runtime"]) {
    const relative = `usr/bin/${name}`;
    const file = path.join(tree, relative);
    const target = path.posix.join(relativeCli, "current/bin", name);
    if (!fs.readFileSync(file).equals(fs.readFileSync(path.join(tree, target)))) {
      throw new Error(`${relative} differs from the Dure CLI payload's ${name}`);
    }
    linked.bytes += fs.statSync(file).size;
    linked.paths.push(relative);
    fs.rmSync(file);
    fs.symlinkSync(path.posix.relative("usr/bin", target), file);
  }
  return linked;
}

/**
 * Add the staged Dure CLI payload to this version's Debian package: unpack it
 * with its control files, add the payload with its links and modes, link the
 * Hmux programs in usr/bin to it, extend
 * md5sums and Installed-Size, give every entry its packaged mode, rebuild it
 * with root ownership as Tauri's archive has, and check the rebuilt package
 * unpacks to that payload and has no entry with group or other write access.
 * A package that already holds the payload is rebuilt only when it has such
 * an entry. Returns whether it added the payload.
 */
export function finishDeb({ root = process.cwd(), bundleRoot, arch, cli, dpkg = dpkgDeb, contents = debContents }) {
  assertArchitecture(arch);
  cli ??= stagedDureCli(root, arch);
  const { productName, version } = readConfig(root);
  const entry = packagesFor(version, arch).find((candidate) => candidate.format === "deb");
  const deb = path.join(bundleRoot, FORMATS.deb.directory, entry.name);
  if (!fs.lstatSync(deb, { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`expected the Debian package ${deb}`);
  }
  const relativeCli = path.posix.join("usr/lib", productName, DURE_CLI);
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "dure-deb-finish-"));
  try {
    const tree = path.join(scratch, "package");
    dpkg(["--raw-extract", deb, tree]);
    if (!fs.existsSync(path.join(tree, "usr/lib", productName, "resources"))) {
      throw new Error(`the Debian package has no resource directory usr/lib/${productName}/resources`);
    }
    const added = placeDureCli(cli, path.join(tree, relativeCli));
    if (!added && writableDebEntries(contents(deb)).length === 0) return false;
    if (added) {
      let bytes = 0;
      const sums = [];
      for (const line of cli.listing) {
        const [relative, mode] = line.split(" ");
        if (relative.endsWith("/") || mode === "->") continue;
        const file = path.join(tree, relativeCli, relative);
        bytes += fs.statSync(file).size;
        sums.push(`${digest("md5", file)}  ${relativeCli}/${relative}\n`);
      }
      const linked = linkHmuxPrograms(tree, relativeCli);
      bytes -= linked.bytes;
      // md5sums lists regular files only.
      const sumsFile = path.join(tree, "DEBIAN/md5sums");
      const kept = fs.readFileSync(sumsFile, "utf8").split("\n")
        .filter((line) => line && !linked.paths.some((file) => line.endsWith(`  ${file}`)));
      fs.writeFileSync(sumsFile, `${kept.join("\n")}\n${sums.join("")}`);
      const controlFile = path.join(tree, "DEBIAN/control");
      const control = fs.readFileSync(controlFile, "utf8");
      const installedSize = control.match(/^Installed-Size: (\d+)$/m);
      if (!installedSize) throw new Error("the Debian package control file has no Installed-Size");
      fs.writeFileSync(controlFile, control.replace(
        installedSize[0],
        `Installed-Size: ${Number(installedSize[1]) + Math.ceil(bytes / 1024)}`,
      ));
    }
    settlePackagedModes(tree);
    const rebuilt = path.join(scratch, entry.name);
    dpkg(["--root-owner-group", "-Zgzip", "--build", tree, rebuilt]);
    const check = path.join(scratch, "check");
    dpkg(["--extract", rebuilt, check]);
    if (!sameListing(treeListing(path.join(check, relativeCli)), cli.listing)) {
      throw new Error("the rebuilt Debian package does not hold the staged Dure CLI payload");
    }
    requireStandardModes(writableDebEntries(contents(rebuilt)), "the rebuilt Debian package");
    fs.copyFileSync(rebuilt, deb);
    return added;
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}

function extractGzipTar(archive, directory) {
  execFileSync("tar", ["-xpzf", archive, "-C", directory], { stdio: ["ignore", "ignore", "inherit"] });
}

/**
 * Write this version's backend payload for `arch` to <bundle-root>/backend:
 * the staged Dure CLI payload alone, as LINUX_BACKEND_PAYLOAD_ROOT in a gzip
 * tar with the packaged modes. It is written beside the previous one, which
 * an earlier build of the same version may have left, and replaces it only
 * once it unpacks to exactly the staged payload. Returns its path.
 */
export async function finishBackendPayload({ root = process.cwd(), bundleRoot, arch, cli, extract = extractGzipTar }) {
  assertArchitecture(arch);
  cli ??= stagedDureCli(root, arch);
  const { version } = readConfig(root);
  const entry = packagesFor(version, arch).find((candidate) => candidate.format === "backend");
  const archive = path.join(bundleRoot, FORMATS.backend.directory, entry.name);
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  // Hidden and without the format's ending, so `collect` never takes it.
  const written = path.join(path.dirname(archive), `.${entry.name}.${process.pid}.partial`);
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "dure-backend-payload-check-"));
  try {
    fs.rmSync(written, { force: true });
    await writeGzipTar({ directory: path.dirname(cli.payload), name: LINUX_BACKEND_PAYLOAD_ROOT, output: written, mode: packagedMode });
    extract(written, scratch);
    const unpacked = fs.readdirSync(scratch);
    const top = path.join(scratch, LINUX_BACKEND_PAYLOAD_ROOT);
    if (unpacked.length !== 1 || unpacked[0] !== LINUX_BACKEND_PAYLOAD_ROOT || !sameListing(treeListing(top), cli.listing)) {
      throw new Error(`the backend payload ${entry.name} does not unpack to exactly the staged Dure CLI payload`);
    }
    fs.renameSync(written, archive);
  } finally {
    fs.rmSync(written, { force: true });
    fs.rmSync(scratch, { recursive: true, force: true });
  }
  return archive;
}

/** Complete this architecture's AppImage, Debian package and backend payload
 * after `tauri build`. */
export async function finishLinuxPackages({ root = process.cwd(), bundleRoot, arch }) {
  assertArchitecture(arch);
  const cli = stagedDureCli(root, arch);
  const appImage = finishAppImage({ root, bundleRoot, arch, cli });
  const deb = finishDeb({ root, bundleRoot, arch, cli });
  const backendPayload = await finishBackendPayload({ root, bundleRoot, arch, cli });
  return { ...appImage, buildId: cli.buildId, addedDureCliToDeb: deb, backendPayload };
}

export function collectLinuxPackages({ root = process.cwd(), bundleRoot, arch, output }) {
  assertArchitecture(arch);
  const appimage = path.join(bundleRoot, FORMATS.appimage.directory);
  if (fs.existsSync(path.join(appimage, FINISH_PENDING))) throw new Error(stoppedFinish(appimage));
  const { version } = readConfig(root);
  fs.mkdirSync(output);
  for (const entry of packagesFor(version, arch)) {
    const { directory: folder, extension } = FORMATS[entry.format];
    const directory = path.join(bundleRoot, folder);
    const found = fs.readdirSync(directory).filter((name) => name.endsWith(extension));
    if (found.length !== 1 || found[0] !== entry.name) {
      throw new Error(`expected exactly ${entry.name} in ${directory}, found ${found.join(", ") || "nothing"}`);
    }
    const source = path.join(directory, entry.name);
    requirePackageFile(source);
    fs.copyFileSync(source, path.join(output, entry.name), fs.constants.COPYFILE_EXCL);
  }
  return output;
}

function tauriSign(root, file) {
  // The Tauri CLI reads TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) from the
  // environment and writes `<file>.sig`; nothing here prints or stores it.
  execFileSync("corepack", ["pnpm", "exec", "tauri", "signer", "sign", file], {
    cwd: root,
    stdio: ["ignore", "ignore", "inherit"],
  });
}

function gzipToFile(args, destination, options) {
  const fd = fs.openSync(destination, "wx");
  try {
    execFileSync("gzip", args, { ...options, stdio: ["ignore", fd, "pipe"] });
  } finally {
    fs.closeSync(fd);
  }
}

// Read only the two entries needed for handover. Never unpack or run the
// downloaded payload on the signing host.
function backendManifest(tar, version, options) {
  const entries = execFileSync("tar", ["-tf", tar], {
    ...options, encoding: "utf8", maxBuffer: 16 * 1024 * 1024,
  }).split("\n");
  const prefix = `${LINUX_BACKEND_PAYLOAD_ROOT}/versions/`;
  const manifests = entries.filter((name) =>
    name.startsWith(prefix) && name.endsWith("/install.json") && name.split("/").length === 4);
  const [entry] = manifests;
  const build = entry?.split("/")[2];
  if (manifests.length !== 1 || !build.startsWith(`${version}+`) ||
      !/^[0-9.]+\+[a-f0-9]{16}$/.test(build) || entries.includes(`${entry}.sig`)) {
    throw new Error("expected one unsigned backend install.json for this release");
  }
  const read = (name, maxBuffer) => execFileSync("tar", ["-xOf", tar, name], { ...options, maxBuffer });
  const bytes = read(entry, 64 * 1024);
  const manifest = JSON.parse(bytes);
  const program = `${prefix}${build}/bin/dure-control-plane`;
  if (manifest.schemaVersion !== 3 || manifest.buildId !== build ||
      manifest.controlPlaneCommand !== "dure-control-plane" ||
      entries.filter((name) => name === program).length !== 1 ||
      manifest.bundle?.controlPlane?.digest !== createHash("sha256").update(read(program, 256 * 1024 * 1024)).digest("hex")) {
    throw new Error("the backend payload does not match its install.json");
  }
  return { entry, bytes };
}

function signBackendManifest(source, destination, version, signAndCheck) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "dure-sign-backend-"));
  // Only the pinned signer needs the signing environment.
  const options = { cwd: scratch, env: { PATH: process.env.PATH, COPYFILE_DISABLE: "1" } };
  try {
    const tar = path.join(scratch, "payload.tar");
    gzipToFile(["-dc", path.resolve(source)], tar, options);
    const { entry, bytes } = backendManifest(tar, version, options);
    const file = path.join(scratch, entry);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, bytes);
    signAndCheck(file);
    // Use the manifest's package metadata, independent of the signing host.
    execFileSync("python3", ["-I", "-c", `
import os, sys, tarfile
archive, manifest = sys.argv[1:]
with tarfile.open(archive, "a", format=tarfile.USTAR_FORMAT) as bundle:
    source = bundle.getmember(manifest)
    entry = tarfile.TarInfo(manifest + ".sig")
    entry.uid, entry.gid = source.uid, source.gid
    entry.uname, entry.gname = source.uname, source.gname
    entry.mtime, entry.mode = source.mtime, 0o644
    with open(entry.name, "rb") as signature:
        entry.size = os.fstat(signature.fileno()).st_size
        bundle.addfile(entry, signature)
`, tar, entry], options);
    gzipToFile(["-nc", tar], destination, options);
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}

export function signLinuxPackages({ root = process.cwd(), input, output, sign = tauriSign }) {
  const config = readConfig(root);
  const tag = `v${config.version}`;
  const present = fs.readdirSync(input).sort();
  // A release of a source from before the backend payloads builds none.
  const backend = withBackendPayloads(present, tag);
  const packages = packagesFor(config.version, undefined, { backend });
  const expected = packages.map((entry) => entry.name).sort();
  if (JSON.stringify(present) !== JSON.stringify(expected)) {
    throw new Error(`Linux packages and backend payloads to sign must be exactly ${expected.join(", ")}`);
  }
  // Every download is checked before the updater key signs any of them.
  for (const name of expected) requirePackageFile(path.join(input, name));
  const signAndCheck = (file) => {
    sign(root, file);
    const signature = fs.readFileSync(`${file}.sig`, "utf8").trim();
    verifyUpdaterSignature(file, config.plugins.updater.pubkey, signature);
  };
  // The workflow can sign an older tag whose launcher counts an extra file
  // in its immutable digest. Check the launcher from the tag being packaged.
  const launcher = path.join(root, "cli/lib/dure-cli-channel-launcher.mjs");
  const signsManifest = backend && fs.readFileSync(launcher, "utf8").includes('"install.json.sig"');
  fs.mkdirSync(output);
  for (const entry of packages) {
    const file = path.join(output, entry.name);
    const source = path.join(input, entry.name);
    if (entry.format === "backend" && signsManifest) {
      signBackendManifest(source, file, config.version, signAndCheck);
    } else {
      fs.copyFileSync(source, file, fs.constants.COPYFILE_EXCL);
    }
    signAndCheck(file);
  }
  const written = fs.readdirSync(output).sort();
  if (JSON.stringify(written) !== JSON.stringify(linuxReleaseAssetNames(tag, { backend }))) {
    throw new Error("signed Linux packages differ from the release asset set");
  }
  return output;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const [command, ...rest] = process.argv.slice(2);
    if (command === "finish" && rest.length === 2) {
      const [bundleRoot, arch] = rest;
      const result = await finishLinuxPackages({ bundleRoot: path.resolve(bundleRoot), arch });
      console.log(result.restored.length
        ? `Restored ${result.restored.length} executables in the AppImage: ${result.restored.join(", ")}`
        : "The AppImage already held every bundled executable unchanged");
      if (result.settledModes > 0) console.log(`Packed ${result.settledModes} AppImage entries with standard modes`);
      console.log(`Dure CLI ${result.buildId}: ${result.addedDureCli ? "added to" : "already in"} the AppImage, ${result.addedDureCliToDeb ? "added to" : "already in"} the Debian package, written alone to ${result.backendPayload}`);
    } else if (command === "collect" && rest.length === 3) {
      const [bundleRoot, arch, output] = rest;
      console.log(collectLinuxPackages({ bundleRoot: path.resolve(bundleRoot), arch, output: path.resolve(output) }));
    } else if (command === "sign" && rest.length === 2) {
      const [input, output] = rest;
      console.log(signLinuxPackages({ input: path.resolve(input), output: path.resolve(output) }));
    } else {
      throw new Error(
        "usage: linux-release-packages.mjs finish <bundle-root> <x86_64|aarch64> | collect <bundle-root> <x86_64|aarch64> <output> | sign <packages> <output>",
      );
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
