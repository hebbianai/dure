// A file that an agent's output names, read from the machine the agent runs
// on: the rules a path in terminal text and a link in Chat share. Pure, so
// each surface only finds its own links and opens what this places.

import { containsCliControlCharacter } from "@/lib/cli/cliTextBoundary";
import type { FileRevealPosition } from "@/lib/files/fileReveal";
import type { FileTarget } from "@/lib/files/fileTarget";

/** A path as it was written, with the 1-based line it points at. */
export interface FileLocation {
	readonly path: string;
	readonly line?: number;
	readonly column?: number;
}

/** The machine that names a path, and the folders the path is read from. */
export interface FileLocationContext {
	readonly backend:
		| { readonly source: "local" }
		| { readonly source: "ssh"; readonly hostId: string };
	/** The folder against which relative paths resolve. */
	readonly workingDirectory?: string;
	/** The local home folder, for a local `~/`. An SSH Host's shell expands a
	 * leading `~/` itself, so remote paths keep it. */
	readonly homeDirectory?: string;
}

/** A file to open in the file viewer, and the line to show there. */
export interface LocatedFile {
	readonly target: FileTarget;
	readonly reveal?: FileRevealPosition;
}

const WINDOWS_DRIVE = /^[A-Za-z]:[\\/]/;
const WINDOWS_ROOT = /^(?:[A-Za-z]:[\\/]|\\\\)/;

export function isRootedPath(path: string): boolean {
	return path.startsWith("/") || WINDOWS_ROOT.test(path);
}

/** The absolute path `path` names on the context's machine, or null when a
 * relative path has no working folder to resolve against. */
export function resolveFilePath(
	path: string,
	context: FileLocationContext,
): string | null {
	if (path.startsWith("~/")) {
		if (context.backend.source === "ssh") return path;
		return context.homeDirectory
			? joinPath(context.homeDirectory, path.slice(2))
			: null;
	}
	if (isRootedPath(path)) return normalizePath(path);
	const folder = context.workingDirectory;
	if (!folder) return null;
	// An SSH project may be kept as `~/project`.
	return /^~(?:\/|$)/.test(folder)
		? resolveFilePath(`${folder}/${path}`, context)
		: joinPath(folder, path);
}

/** Where the file viewer opens `location`, or null when its path does not
 * resolve. */
export function locatedFile(
	{ path: written, line, column }: FileLocation,
	context: FileLocationContext,
): LocatedFile | null {
	const path = resolveFilePath(written, context);
	if (!path) return null;
	const target: FileTarget =
		context.backend.source === "ssh"
			? { path, source: "ssh", hostId: context.backend.hostId }
			: { path, source: "local" };
	if (line === undefined) return { target };
	return { target, reveal: column === undefined ? { line } : { line, column } };
}

/** `path#L12`, `path#L12C3` and `path#L12-L20`, or a heading's fragment. A
 * `#` before a slash belongs to a folder's name. */
const FRAGMENT = /#([^#\\/]*)$/;
const LINE_FRAGMENT = /^L(\d+)(?:C(\d+))?(?:-.*)?$/;
/** `path:12` and `path:12:3`. */
const LINE_SUFFIX = /^(.+?):(\d+)(?::(\d+))?$/;
const URL_SCHEME = /^[A-Za-z][A-Za-z0-9+.-]*:/;
/** A share on another machine. Opening one signs in to that machine, so a
 * link whose text may say anything never does. */
const NETWORK_SHARE = /^[\\/]{2}/;

/** The file a Markdown link's destination names, or null when it is a web
 * address, another scheme or a place in the same text. */
export function fileLocationFromHref(href: string): FileLocation | null {
	const written = href
		.replace(/^file:\/\/(?=\/)/i, "")
		.replace(/^\/(?=[A-Za-z]:[\\/])/, "");
	const fragment = LINE_FRAGMENT.exec(FRAGMENT.exec(written)?.[1] ?? "");
	const reference = decoded(written.replace(FRAGMENT, ""));
	const suffix = LINE_SUFFIX.exec(reference);
	// Without a folder or an extension, `word:12` is a scheme, as in `tel:12`.
	const located = suffix && /[.\\/]/.test(suffix[1]) ? suffix : null;
	const path = located ? located[1] : reference;
	if (
		!path ||
		NETWORK_SHARE.test(path) ||
		(URL_SCHEME.test(path) && !WINDOWS_DRIVE.test(path)) ||
		containsCliControlCharacter(path)
	)
		return null;
	const line = position(located?.[2] ?? fragment?.[1]);
	const column = position(located ? located[3] : fragment?.[2]);
	return {
		path,
		...(line === undefined ? {} : { line }),
		...(line === undefined || column === undefined ? {} : { column }),
	};
}

/** A 1-based line or column; nothing for one that is absent or 0. */
function position(text: string | undefined): number | undefined {
	return Number(text) || undefined;
}

/** Markdown percent-encodes a destination; a name with a bare `%` stays. */
function decoded(text: string): string {
	try {
		return decodeURIComponent(text);
	} catch {
		return text;
	}
}

function joinPath(base: string, relative: string): string {
	const separator = WINDOWS_ROOT.test(base) ? "\\" : "/";
	return normalizePath(`${base}${separator}${relative}`);
}

/** Resolves `.` and `..` so one file keeps one document identity. */
function normalizePath(path: string): string {
	const windows = WINDOWS_ROOT.test(path);
	const separator = windows ? "\\" : "/";
	const parts = path.split(windows ? /[\\/]+/ : /\/+/);
	const root = windows
		? path.startsWith("\\\\")
			? "\\\\"
			: `${parts.shift() ?? ""}\\`
		: "/";
	const resolved: string[] = [];
	for (const part of parts) {
		if (!part || part === ".") continue;
		if (part === "..") resolved.pop();
		else resolved.push(part);
	}
	return root + resolved.join(separator);
}
