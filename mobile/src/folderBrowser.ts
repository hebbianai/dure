import { foldersAbove, pathBasename, pathInFolder } from "@/lib/files/paths";
import type { FolderBrowserEntry } from "./ipc";

export type FolderBrowserStage =
	| { readonly kind: "loading"; readonly rootPath?: string }
	| {
			readonly kind: "failed";
			readonly message: string;
			readonly rootPath?: string;
	  }
	| {
			readonly kind: "ready";
			readonly rootPath: string;
			readonly path: string;
			readonly entries: readonly FolderBrowserEntry[];
	  };

export interface NewFolderDraft {
	readonly name: string;
	readonly busy: boolean;
	readonly error?: string;
}

export interface FolderBrowserModel {
	readonly hubId: string;
	readonly boxLabel: string;
	readonly hosts: readonly FolderBrowserHost[];
	readonly stage: FolderBrowserStage;
	readonly hostOpen: boolean;
	readonly create?: NewFolderDraft;
}

export interface FolderBrowserHost {
	readonly id: string;
	readonly label: string;
}

export interface FolderPathRow {
	readonly label: string;
	readonly path: string;
	readonly depth: number;
	readonly selected: boolean;
}

export function folderName(path: string): string {
	return pathBasename(path, "/");
}

/** The home folder itself, or a path that goes on with a separator after it. */
const isInside = (rootPath: string, path: string) =>
	path.startsWith(rootPath) &&
	pathInFolder(path, rootPath) &&
	/^(?:[\\/]|$)/.test(path.slice(rootPath.length));

export function displayPath(rootPath: string, path: string): string {
	return isInside(rootPath, path) ? `~${path.slice(rootPath.length)}` : path;
}

/** Build the expanded ancestor rows ending at the current folder. */
export function pathRows(rootPath: string, path: string): FolderPathRow[] {
	if (!isInside(rootPath, path)) {
		return [{ label: folderName(path), path, depth: 0, selected: true }];
	}
	const below = [path, ...foldersAbove(path)].filter((folder) => folder.length > rootPath.length);
	return [rootPath, ...below.reverse()].map((folder, depth) => ({
		label: depth === 0 ? "~" : folderName(folder),
		path: folder,
		depth,
		selected: folder === path,
	}));
}
