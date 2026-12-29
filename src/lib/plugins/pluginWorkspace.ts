import { pathInFolder, pathKey, withoutTrailingSlash } from "@/lib/files/paths";
import { fnv1a32Hex } from "@/lib/platform/hash";
import type { Project } from "@/types";

export interface PluginWorkspaceFocus {
	cwd: string;
	source: "local" | "ssh";
	hostId?: string;
}

export interface PluginWorkspaceContext {
	root: string;
	projectId: string | null;
	scopeKey: string | null;
	watchKey: string;
	source: "local" | "ssh";
}

/** Plugin workspace identity is shared by settings and contributed views.
 * Registered projects execute from their declared root, never a terminal's
 * mutable current directory. */
export function pluginWorkspaceContext(
	focus: PluginWorkspaceFocus | null,
	projects: Project[],
): PluginWorkspaceContext | null {
	if (!focus) return null;
	const project = projects
		.filter((candidate) =>
			focus.source === "ssh"
				? candidate.kind === "ssh" && candidate.sshHostId === focus.hostId
				: candidate.kind === "local",
		)
		.filter((candidate) => pathInFolder(focus.cwd, candidate.path))
		.sort(
			(left, right) => pathKey(right.path).length - pathKey(left.path).length,
		)[0];
	const workspaceRoot = withoutTrailingSlash(project?.path ?? focus.cwd) || "/";
	const scopeKey = project
		? `${project.kind}:${project.sshHostId ?? "local"}:${project.id}`
		: null;
	return {
		root: workspaceRoot,
		projectId: project?.id ?? null,
		scopeKey,
		watchKey:
			scopeKey ??
			`${focus.source}:${focus.hostId ?? "local"}:unregistered:${fnv1a32Hex(pathKey(focus.cwd))}`,
		source: focus.source,
	};
}
