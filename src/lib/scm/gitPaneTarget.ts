// A Git pane shows one checkout, found by where it is rather than by the
// project that registered it: a project's primary checkout, an agent's linked
// worktree or a folder nobody added, on this machine or over SSH.
//
// Its params name that location with the coordinates a file viewer pane uses
// (`path`, `source` and, over SSH, `hostId`), so the pane closes with its SSH
// host through the same host ownership every pane that names a host follows
// (paneHostIdentity). Removing a project or an agent leaves it open; a checkout
// git can no longer read says so in the pane.

import { withoutTrailingSlash } from "@/lib/files/paths";
import type { RepositoryLocation } from "@/lib/scm/repositoryLocation";
import type { SerializedPanelRef } from "@/lib/workspace/layout/layoutLifecycle";
import {
	mapPersistedPaneDefinitions,
	paneContentComponent,
} from "@/lib/workspace/layout/persistedPaneLayout";
import type { Project } from "@/types";

export type GitPaneParams = {
	readonly path: string;
	readonly source: "local" | "ssh";
	readonly hostId?: string;
};

/** The params of the Git pane for a location. A trailing slash names the same
 *  folder, so it is dropped here and two openings of one root match. */
export function gitPaneParams({
	path,
	kind,
	sshHostId,
}: RepositoryLocation): GitPaneParams {
	const root = withoutTrailingSlash(path);
	return kind === "ssh"
		? { path: root, source: "ssh", ...(sshHostId ? { hostId: sshHostId } : {}) }
		: { path: root, source: "local" };
}

/** The location a Git pane's params name, or undefined when they name none
 *  (an SSH location must name its host). */
export function gitPaneLocationFromParams(
	params: Readonly<Record<string, unknown>>,
): RepositoryLocation | undefined {
	const { path, source, hostId } = params;
	if (typeof path !== "string" || !path) return undefined;
	if (source === "local") return { path, kind: "local" };
	return source === "ssh" && typeof hostId === "string" && hostId
		? { path, kind: "ssh", sshHostId: hostId }
		: undefined;
}

/** The location a Git pane shows; undefined for any other pane. */
export function gitPaneLocation(
	pane: Pick<SerializedPanelRef, "component" | "params">,
): RepositoryLocation | undefined {
	return pane.component === "git"
		? gitPaneLocationFromParams(pane.params)
		: undefined;
}

/** One key per checkout: the same root on the same host. */
export function gitPaneKey(location: RepositoryLocation): string {
	const { path, source, hostId } = gitPaneParams(location);
	return JSON.stringify([source, hostId ?? "", path]);
}

function record(value: unknown): Record<string, unknown> | undefined {
	return value && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

/** Git panes saved before they were keyed by location name their project
 *  (`{ projectId }`). Saved state is read here with its projects, so each such
 *  pane is given that project's location once and is an ordinary Git pane from
 *  then on. A pane whose project is gone keeps its params; it shows that its
 *  project was not found. */
export function locateSavedGitPanes(
	layouts: Record<string, unknown>,
	projects: readonly Project[],
): Record<string, unknown> {
	return mapPersistedPaneDefinitions(layouts, (_panelId, value) => {
		const panel = record(value);
		const params = record(panel?.params);
		if (
			!panel ||
			!params ||
			paneContentComponent(panel) !== "git" ||
			typeof params.projectId !== "string"
		) {
			return value;
		}
		const project = projects.find(
			(candidate) => candidate.id === params.projectId,
		);
		return project ? { ...panel, params: gitPaneParams(project) } : value;
	});
}
