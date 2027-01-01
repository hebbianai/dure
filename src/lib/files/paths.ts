// 경로 문자열 유틸 — basename 7중·정규화 4중 복제를 통합(2026-08-03 구조
// 위생 감사). lib가 components를 import할 수 없어 spaceBasename(useSpaces)을
// 재사용 못 한 채 사본이 증식하던 패턴을 끊는다.
//
// scm/worktreePlan.ts의 normalizePath(`..`/`.` 세그먼트 해석)는 다른 의미론
// — 여기로 통합 금지.

/** A Windows path has a drive or a share as its root; Git writes a share as
 *  `//server/share`. In any other path a backslash is part of a name. */
function isWindowsPath(path: string): boolean {
	return /^(?:[A-Za-z]:(?:[\\/]|$)|\\\\|\/\/[^\\/]+\/[^\\/])/.test(path);
}

/** An absolute POSIX, Windows drive, or UNC path. */
export function isAbsolutePath(path: string): boolean {
	return path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\");
}

/** The names a path is made of. */
export function pathNames(path: string): string[] {
	return path.split(isWindowsPath(path) ? /[\\/]/ : "/").filter(Boolean);
}

/** A path by its names, each with the separator after it: put together they
 *  are the path, whole. */
export function pathParts(path: string): { name: string; separator: string }[] {
	const parts = path.split(isWindowsPath(path) ? /([\\/])/ : /(\/)/);
	return parts.flatMap((name, at) => (at % 2 ? [] : [{ name, separator: parts[at + 1] ?? "" }]));
}

/** What every spelling of one folder has in common, to compare and never to
 *  show. On Windows Git writes `/` where others write `\`, an earlier Dure
 *  kept the long form (`\\?\C:\…`), and capital letters make no difference. */
export function pathKey(path: string): string {
	if (!isWindowsPath(path)) return withoutTrailingSlash(path);
	return path
		.replace(/^\\\\\?\\(UNC\\)?/i, (_, share) => (share ? "\\\\" : ""))
		.replace(/\\/g, "/")
		.replace(/\/+$/, "")
		.toLowerCase();
}

/** Whether a folder key (`pathKey`) is `folder` itself or inside it. */
export function pathKeyInFolder(path: string, folder: string): boolean {
	if (!folder || !path) return false;
	if (path === folder) return true;
	return folder === "/"
		? path.startsWith("/") && !path.startsWith("//")
		: path.startsWith(`${folder}/`);
}

/** Whether `path` is `folder` itself or inside it, regardless of how a
 *  Windows path is written. */
export function pathInFolder(path: string, folder: string): boolean {
	return pathKeyInFolder(pathKey(path), pathKey(folder));
}

/** 경로의 마지막 세그먼트(빈 세그먼트·trailing slash 무시). 세그먼트가 없으면
 *  fallback(기본: 원본 경로). */
export function pathBasename(path: string, fallback: string = path): string {
	return pathNames(path).pop() ?? fallback;
}

/** The folder above the last segment ("" when there is none) — the muted
 *  hint beside a file or folder name in Spaces rows and menus. */
export function pathParentName(path: string): string {
	return pathNames(path).slice(-2, -1)[0] ?? "";
}

/** A folder with the one above it, as "work/app": enough to tell two folders
 *  of one name apart. */
export function pathLastFolders(path: string): string {
	return pathNames(path).slice(-2).join("/");
}

/** The folders above an absolute path, nearest first, without the filesystem
 *  root. A Windows path has a drive or a share as its root; in a POSIX path a
 *  backslash is part of a name. */
export function foldersAbove(path: string): string[] {
	const posix = path.startsWith("/");
	const root = (
		posix ? /^\/+/ : /^(?:[A-Za-z]:[\\/]+|\\\\[^\\/]+[\\/]+[^\\/]+[\\/]*)/
	).exec(path)?.[0];
	if (root === undefined) return [];
	const above: string[] = [];
	for (let end = path.length - 1; end > root.length; end -= 1) {
		if (path[end] === "/" || (!posix && path[end] === "\\")) {
			above.push(path.slice(0, end));
		}
	}
	return above;
}

/** 백슬래시를 슬래시로 통일하고 trailing slash를 제거한다. 루트는 "/"로. */
export function normalizeSlashPath(value: string): string {
	const normalized = value.replace(/\\/g, "/").replace(/\/+$/, "");
	return normalized || "/";
}

/** The same folder without its trailing slashes; the root stays "/" (and a
 * Windows drive root keeps one separator). Unlike trimTrailingSlash it keeps
 * whitespace, which a folder name may end with. */
export function withoutTrailingSlash(path: string): string {
	const driveRoot = /^((?:\\\\\?\\)?[A-Za-z]:)([\\/]+)$/.exec(path);
	if (driveRoot) return `${driveRoot[1]}${driveRoot[2][0]}`;
	if (isWindowsPath(path)) return path.replace(/[\\/]+$/, "") || path;
	return path.replace(/\/+$/, "") || path;
}

/** trim + trailing slash 제거("/" 특례 유지) — cwd 소유 판정 계열의 계약. */
export function trimTrailingSlash(value: string): string {
	const trimmed = value.trim();
	if (trimmed === "/") return trimmed;
	return trimmed.replace(/\/+$/u, "");
}
