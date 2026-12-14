import * as childProcess from "node:child_process";

// The one place this driver starts programs (scripts/lib/program-launch-boundary.mjs
// keeps it so), and only by an absolute path the driver names itself: a bare
// name or a relative path, which a PATH search or the current folder would
// complete, is refused, and so is a shell.

// On Windows a drive-absolute (`C:\`) or UNC (`\\server\share`) path; any
// other path is read against a current folder or drive.
const ABSOLUTE = process.platform === "win32" ? /^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/])/u : /^\//u;

function checked(file, options) {
	if (typeof file !== "string" || !ABSOLUTE.test(file)) {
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
