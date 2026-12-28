import * as childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";

// The standalone CLI installer and the host share this path and launch boundary.
// On Windows Rust checks the ACLs on the supplied paths and their inheritance
// before starting the host. Node can't check those ACLs. Its mode and uid are
// placeholders, but lstat still identifies links (including junctions).
export function isEndpoint(value, platform = process.platform) {
	if (typeof value !== "string" || value.includes("\0")) return false;
	return platform === "win32"
		? /^\\\\\.\\pipe\\dure-[0-9a-f]{32}$/u.test(value)
		: path.posix.isAbsolute(value);
}

/** Whether a variable of the backend's environment can go on to Claude. Windows
 * has names of its own that no Unix shell could set, as `ProgramFiles(x86)`. */
export function isEnvironmentName(name, platform = process.platform) {
	return (platform === "win32" ? /^[^=\u0000-\u001f]+$/u : /^[A-Za-z_][A-Za-z0-9_]*$/u).test(name);
}

export function setPrivateMode(target, mode) {
	if (process.platform !== "win32") fs.chmodSync(target, mode);
}

function owned(stat, platform) {
	return platform === "win32" || typeof process.geteuid !== "function" ||
		Number(stat.uid) === process.geteuid();
}

export function privateMode(stat, platform = process.platform) {
	return platform === "win32" || (Number(stat.mode) & 0o077) === 0;
}

export function ownedDirectory(stat, platform = process.platform) {
	return stat.isDirectory() && !stat.isSymbolicLink() && owned(stat, platform);
}

export function privateDirectory(stat, platform = process.platform) {
	return ownedDirectory(stat, platform) && privateMode(stat, platform);
}

export function ownedSocket(stat) {
	return stat.isSocket() && !stat.isSymbolicLink() && owned(stat, process.platform);
}

export function privateFile(stat, { min = 0, max, single = false }, platform = process.platform) {
	return stat.isFile() && !stat.isSymbolicLink() && stat.size >= min && stat.size <= max &&
		(!(single || platform === "win32") || Number(stat.nlink) === 1) &&
		owned(stat, platform) && privateMode(stat, platform);
}

export function safeExecutable(stat, { managed, max }, platform = process.platform) {
	if (!stat.isFile() || stat.isSymbolicLink() || stat.size < 1 || stat.size > max) return false;
	if ((managed || platform === "win32") && stat.nlink !== 1n) return false;
	if (platform === "win32") return true;
	return (stat.mode & 0o111n) !== 0n && (stat.mode & 0o022n) === 0n &&
		(owned(stat, platform) || (!managed && stat.uid === 0n));
}

export function sameOpenFile(left, right) {
	return left.dev === right.dev && left.ino === right.ino &&
		left.size === right.size && left.mtimeNs === right.mtimeNs && left.nlink === right.nlink &&
		(process.platform === "win32" || (left.mode === right.mode && left.uid === right.uid));
}

// The one place this driver starts programs (scripts/lib/program-launch-boundary.mjs
// keeps it so), and only by an absolute path the driver names itself: a bare
// name or a relative path, which a PATH search or the current folder would
// complete, is refused, and so is a shell.

// On Windows a drive-absolute (`C:\`) or UNC (`\\server\share`) path; any
// other path is read against a current folder or drive.
const ABSOLUTE = process.platform === "win32" ? /^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/])/u : /^\//u;

export function absoluteProgramPath(file) {
	return typeof file === "string" && ABSOLUTE.test(file);
}

function checked(file, options) {
	if (!absoluteProgramPath(file)) {
		throw new TypeError(`A Dure provider driver starts a program only by its absolute path: ${file}`);
	}
	if (options?.shell) throw new TypeError("A Dure provider driver starts a program without a shell.");
	return file;
}

/** `child_process.spawn` for an absolute program path. */
export function spawn(file, args, options) {
	return childProcess.spawn(checked(file, options), args, options);
}

/** `child_process.spawnSync` for an absolute program path. */
export function spawnSync(file, args, options) {
	return childProcess.spawnSync(checked(file, options), args, options);
}
