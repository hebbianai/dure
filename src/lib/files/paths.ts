// 경로 문자열 유틸 — basename 7중·정규화 4중 복제를 통합(2026-08-03 구조
// 위생 감사). lib가 components를 import할 수 없어 spaceBasename(useSpaces)을
// 재사용 못 한 채 사본이 증식하던 패턴을 끊는다.
//
// scm/worktreePlan.ts의 normalizePath(`..`/`.` 세그먼트 해석)는 다른 의미론
// — 여기로 통합 금지.

/** 경로의 마지막 세그먼트(빈 세그먼트·trailing slash 무시). 세그먼트가 없으면
 *  fallback(기본: 원본 경로). */
export function pathBasename(path: string, fallback: string = path): string {
	return path.split("/").filter(Boolean).pop() ?? fallback;
}

/** The folder above the last segment ("" when there is none) — the muted
 *  hint beside a file or folder name in Spaces rows and menus. */
export function pathParentName(path: string): string {
	return path.split("/").filter(Boolean).slice(-2, -1)[0] ?? "";
}

/** A folder with the one above it, as "work/app": enough to tell two folders
 *  of one name apart. */
export function pathLastFolders(path: string): string {
	return path.split("/").filter(Boolean).slice(-2).join("/");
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

/** The same folder without its trailing slashes; the root stays "/". Unlike
 *  trimTrailingSlash it keeps whitespace, which a folder name may end with. */
export function withoutTrailingSlash(path: string): string {
	return path.replace(/\/+$/, "") || path;
}

/** trim + trailing slash 제거("/" 특례 유지) — cwd 소유 판정 계열의 계약. */
export function trimTrailingSlash(value: string): string {
	const trimmed = value.trim();
	if (trimmed === "/") return trimmed;
	return trimmed.replace(/\/+$/u, "");
}
