// The Project a source-control surface hands to gitExec for a repository it
// reached by location — the focused pane's folder, or a detail request relayed
// from the sidebar — rather than from the registered project list.

import { pathBasename } from "@/lib/files/paths";
import type { FocusCtxSnapshot } from "@/lib/scm/focusCtxBroadcast";
import { projectAtPath } from "@/lib/spaces/projectAdd";
import type { Project } from "@/types";

export interface RepositoryLocation {
	path: string;
	kind: Project["kind"];
	sshHostId?: string;
	/** Defaults to the folder's name. */
	name?: string;
}

export function repositoryProject({
	path,
	kind,
	sshHostId,
	name = pathBasename(path),
}: RepositoryLocation): Project {
	return {
		id: `repository:${path}`,
		name,
		path,
		kind,
		sshHostId,
		isRepo: true,
	};
}

/** The repository under the focused pane. Until the caller has read the
 *  repository's root, the pane's folder stands in for it: git finds the root
 *  above it on its own. */
export function projectForFocus(
	focus: FocusCtxSnapshot,
	root: string = focus.cwd,
): Project {
	return repositoryProject({
		path: root,
		kind: focus.source,
		sshHostId: focus.hostId,
	});
}

/** The registered project whose checkout this repository is: the same root on
 *  the same host, matched as project registration matches. A linked worktree
 *  or a folder nobody added has none — a project's own panes would show a
 *  different checkout than the one reached here. */
export function registeredRepositoryProject(
	projects: readonly Project[],
	{ path, kind, sshHostId }: RepositoryLocation,
): Project | undefined {
	if (kind === "ssh" && !sshHostId) return undefined;
	return projectAtPath(projects, path, kind === "ssh" ? sshHostId : undefined);
}
