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
const WINDOWS_ROOT = /^(?:[A-Za-z]:[\\/]|[\\/]{2})/;
/** A drive in Windows' long form, `\\?\C:\`. */
const LONG_DRIVE = /^[\\/]{2}\?[\\/]+[A-Za-z]:(?=[\\/])/;
/** How a network path starts, and Windows' other long forms. */
const NETWORK_PATH = /^(?:[\\/]{2}|[\\/]\?\?[\\/])/;
const SERVER_AND_SHARE =
	/^[\\/]{2}(?:[?.][\\/]+UNC[\\/]+)?(?![?.][\\/])([^\\/]+)[\\/]+([^\\/]+)/i;

/** The share a path is on, as one spelling; the whole path when it names
 * none. Undefined for a path on the computer itself. */
function networkShare(path: string): string | undefined {
	if (!NETWORK_PATH.test(path) || LONG_DRIVE.test(path)) return undefined;
	const named = SERVER_AND_SHARE.exec(path);
	return (named ? `${named[1]}\\${named[2]}` : path).replace(
		/[A-Z]+/g,
		(name) => name.toLowerCase(),
	);
}

/** Whether `path`, with its `.` and `..` resolved, is on a network share that
 * `from`, the folder or the document naming it, is not on. Such a path is no
 * link in a text, and no preview reads it. */
export function isOnAnotherShare(path: string, from = ""): boolean {
	const share = networkShare(path);
	return share !== undefined && share !== networkShare(from);
}

/** The server a Windows path starts with, however little follows its name. */
const SERVER =
	/^(?:[\\/]{2}(?:[?.][\\/]+UNC[\\/]+)?(?![?.](?:[\\/]|$))|[\\/]\?\?[\\/]+UNC[\\/]+)([^\\/]+)/i;

/** The server a network path names, as written. Undefined where it names none
 * yet, and for a path on the computer itself. */
export function serverOfPath(path: string): string | undefined {
	return SERVER.exec(path)?.[1];
}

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
 * resolve or is on another share than the working folder. */
export function locatedFile(
	{ path: written, line, column }: FileLocation,
	context: FileLocationContext,
): LocatedFile | null {
	const path = resolveFilePath(written, context);
	if (!path || isOnAnotherShare(path, context.workingDirectory)) return null;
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
const FILE_EXTENSION = /\.[A-Za-z0-9_-]*[A-Za-z][A-Za-z0-9_-]*$/;
const URL_SCHEME = /^[A-Za-z][A-Za-z0-9+.-]*:/;
/** A web address without its scheme. A file may end in `.org`, and a .NET
 * folder in `.Net`. */
const HOST_ADDRESS =
	/^(?:\d{1,3}(?:\.\d{1,3}){3}|[^\\/:]+\.(?:com|net))(?=[\\/:]|$)/;

/** A folder, which the file viewer has nothing to show of. */
const FOLDER = /[\\/]$/;

/** Whether the last name in `path` ends in an extension. */
export function hasFileExtension(path: string): boolean {
	return FILE_EXTENSION.test(path);
}

/** Whether a path in a message reads as one file by how it is written: a
 * name with an extension (`app.ts`), a line (`config/app:3`), or a path
 * from home or beside the folder (`~/notes`, `./dist`). What is as often
 * something else is none: an address (`/api/v1/users`), a word, a pattern
 * (`src/*.ts`). */
export function readsAsFile({ path, line }: FileLocation): boolean {
	return (
		!/[*?{}]/.test(path) &&
		(line !== undefined || hasFileExtension(path) || /^(~|\.{1,2})[\\/]/.test(path))
	);
}

/** The file a Markdown link's destination names, or null when it is a web
 * address, another scheme or a place in the same text. */
export function fileLocationFromHref(href: string): FileLocation | null {
	const { name, fragment } = splitFragment(
		href.replace(/^file:\/\/(?=\/)/i, ""),
	);
	const reference = decoded(name).replace(/^\/(?=[A-Za-z]:[\\/])/, "");
	const suffix = LINE_SUFFIX.exec(reference);
	// Without a folder or an extension, `word:12` is a scheme, as in `tel:12`.
	const located = suffix && /[.\\/]/.test(suffix[1]) ? suffix : null;
	const path = located ? located[1] : reference;
	if (
		!path ||
		FOLDER.test(path) ||
		HOST_ADDRESS.test(path) ||
		(URL_SCHEME.test(path) && !WINDOWS_DRIVE.test(path)) ||
		containsCliControlCharacter(path)
	)
		return null;
	const lineFragment = LINE_FRAGMENT.exec(fragment);
	const line = position(located?.[2] ?? lineFragment?.[1]);
	const column = position(located ? located[3] : lineFragment?.[2]);
	return {
		path,
		...(line === undefined ? {} : { line }),
		...(line === undefined || column === undefined ? {} : { column }),
	};
}

/** Splits off a line, a heading or a symbol. A `#` is part of the file's name
 * when only what follows it has the extension, as in `issue#12.md`. */
function splitFragment(written: string): { name: string; fragment: string } {
	const match = FRAGMENT.exec(written);
	if (!match) return { name: written, fragment: "" };
	const name = written.slice(0, match.index);
	const fragment = match[1];
	return name && !hasFileExtension(name) && hasFileExtension(fragment)
		? { name: written, fragment: "" }
		: { name, fragment };
}

/** A 1-based line or column; nothing for one that is absent or 0. */
function position(text: string | undefined): number | undefined {
	return Number(text) || undefined;
}

/** The percent escapes of one UTF-8 character. */
const ESCAPED_CHARACTER =
	/%[0-7][\da-f]|%[cd][\da-f]%[89ab][\da-f]|%e[\da-f](?:%[89ab][\da-f]){2}|%f[\da-f](?:%[89ab][\da-f]){3}/gi;

/** Markdown percent-encodes a destination, and leaves a `%` it takes for an
 * escape, as in `50%off.csv`: that one stays as it is. */
function decoded(text: string): string {
	return text.replace(ESCAPED_CHARACTER, (escaped) => {
		try {
			return decodeURIComponent(escaped);
		} catch {
			return escaped;
		}
	});
}

function joinPath(base: string, relative: string): string {
	const separator = WINDOWS_ROOT.test(base) ? "\\" : "/";
	// A base that is a root already ends in its separator.
	return normalizePath(`${base.replace(/[\\/]+$/, "")}${separator}${relative}`);
}

/** Resolves `.` and `..` so one file keeps one document identity. */
function normalizePath(path: string): string {
	const windows = WINDOWS_ROOT.test(path);
	const separator = windows ? "\\" : "/";
	const parts = path.split(windows ? /[\\/]+/ : /\/+/);
	const share = /^[\\/]{2}/.test(path);
	const drive = windows && !share ? parts.shift() : undefined;
	const root = drive === undefined ? (share ? "\\\\" : "/") : `${drive}\\`;
	// Nothing is above a share or a drive, however its root is written.
	const rootParts = (
		(LONG_DRIVE.exec(path) ?? SERVER_AND_SHARE.exec(path))?.[0] ?? ""
	)
		.split(/[\\/]+/)
		.filter(Boolean).length;
	const resolved: string[] = [];
	for (const part of parts) {
		if (!part || part === ".") continue;
		if (part !== "..") resolved.push(part);
		else if (resolved.length > rootParts) resolved.pop();
	}
	return root + resolved.join(separator);
}
