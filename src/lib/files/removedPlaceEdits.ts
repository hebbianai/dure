import { fileDraftKey } from "@/lib/files/fileTarget";
import { removeFileDraftsUnder } from "@/lib/ipc/fileDrafts";
import { useStore } from "@/store";
import type { Project } from "@/types";

const scopeOf = (project: Project) =>
	fileDraftKey({
		source: project.kind,
		hostId: project.sshHostId,
		path: project.path,
	});

/** The place is gone from Dure by then, so a copy that stays is reported and
 * not a failed removal. */
const drop = (scope: string, except?: string[]) =>
	removeFileDraftsUnder(scope, except).catch((error: unknown) =>
		console.warn("[files] unsaved copies of a removed place stayed", error),
	);

/** The unsaved edits kept for a removed project go with it (#4123). A project
 * inside it that stays keeps its own. */
export const dropEditsOfRemovedProject = (removed: Project) =>
	drop(
		scopeOf(removed),
		useStore
			.getState()
			.projects.filter((project) => project.id !== removed.id)
			.map(scopeOf),
	);

export const dropEditsOfRemovedSshHost = (hostId: string) =>
	drop(fileDraftKey({ source: "ssh", hostId, path: "" }));
