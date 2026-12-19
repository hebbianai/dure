import { useMemo } from "react";
import type { FileLinkOpener } from "@/components/common/SafeMarkdown";
import { useWorkspaceRuntimeDesktopId } from "@/components/workspace/WorkspaceRuntimeContext";
import { agentLocation } from "@/lib/agents/agentHostReferences";
import {
	type FileLocation,
	type FileLocationContext,
	fileLocationFromHref,
	locatedFile,
} from "@/lib/files/fileLocation";
import { openFileViewer } from "@/lib/files/fileViewerPane";
import { homeDir } from "@/lib/ipc";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether only a click can place `location`, from this computer's home. */
function readsHomeFolder(
	{ path }: FileLocation,
	{ backend }: FileLocationContext,
): boolean {
	return backend.source === "local" && path.startsWith("~/");
}

/** Opens `location` in the file viewer, in the Space `desktopId`. */
async function openAgentFile(
	desktopId: string,
	location: FileLocation,
	context: FileLocationContext,
): Promise<void> {
	const homeDirectory = readsHomeFolder(location, context)
		? await homeDir().catch(() => undefined)
		: undefined;
	const file = locatedFile(location, { ...context, homeDirectory });
	if (file) openFileViewer(desktopId, { ...file.target, reveal: file.reveal });
}

/** Opens the files an Agent's messages link, read where the Agent runs and
 * relative to its folder, as paths in its terminal are. Undefined outside a
 * Space, which has no place for a file pane, and while nothing says which
 * computer the Agent runs on. */
export function useAgentFileLinkOpener(
	agent: Pick<Agent, "runtimeBinding" | "projectId" | "worktreePath">,
): FileLinkOpener | undefined {
	const desktopId = useWorkspaceRuntimeDesktopId();
	// A string, so the opener stays the same while the place does: the Host's
	// ID, or "" for this computer.
	const hostId = useStore((state) => {
		const location = agentLocation(agent, state.projects);
		return location && (location.hostId ?? "");
	});
	const workingDirectory = agent.worktreePath;
	return useMemo(() => {
		if (desktopId === undefined || hostId === undefined) return undefined;
		const context: FileLocationContext = {
			backend: hostId ? { source: "ssh", hostId } : { source: "local" },
			workingDirectory,
		};
		return (href) => {
			const location = fileLocationFromHref(href);
			if (!location) return null;
			const opens =
				readsHomeFolder(location, context) || locatedFile(location, context);
			return opens
				? () => void openAgentFile(desktopId, location, context)
				: null;
		};
	}, [desktopId, hostId, workingDirectory]);
}
