import { useMemo } from "react";
import { useWorkspaceRuntimeDesktopId } from "@/components/workspace/WorkspaceRuntimeContext";
import { agentLocation } from "@/lib/agents/agentHostReferences";
import {
	type FileLocation,
	type FileLocationContext,
	fileLocationFromHref,
	locatedFile,
} from "@/lib/files/fileLocation";
import { openFileViewer } from "@/lib/files/fileViewerPane";
import { presentLocalFile } from "@/lib/files/localFilePresentation";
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

/** Opens `location` at its line: in the Space `desktopId`, else in the file window. */
async function openAgentFile(
	desktopId: string | undefined,
	location: FileLocation,
	context: FileLocationContext,
	sessionId: string,
): Promise<void> {
	const homeDirectory = readsHomeFolder(location, context)
		? await homeDir().catch(() => undefined)
		: undefined;
	const file = locatedFile(location, { ...context, homeDirectory });
	if (file && desktopId !== undefined) openFileViewer(desktopId, { ...file.target, reveal: file.reveal });
	else if (file?.target.source === "local") await presentLocalFile(file.target.path, sessionId, { reveal: file.reveal });
}

/** Opens a file an Agent's conversation names: a Markdown link's destination,
 * or a file it holds by path, which no suffix such as `:30` changes. */
export type AgentFileOpener = (file: string | FileLocation) => (() => void) | null;

/** Opens the files an Agent's messages link, read where the Agent runs and
 * relative to its folder, as paths in its terminal are. Undefined without
 * an Agent, outside a Space for one on another computer, whose files the
 * file window can't read, and while nothing says which computer it runs on. */
export function useAgentFileLinkOpener(
	agent: Pick<Agent, "runtimeBinding" | "projectId" | "worktreePath" | "sessionId"> | undefined,
): AgentFileOpener | undefined {
	const desktopId = useWorkspaceRuntimeDesktopId();
	// A string, so the opener stays the same while the place does: the Host's
	// ID, or "" for this computer.
	const hostId = useStore((state) => {
		const location = agent && agentLocation(agent, state.projects);
		return location && (location.hostId ?? "");
	});
	const workingDirectory = agent?.worktreePath;
	// Read only with an agent: without one no place is known, just below.
	const sessionId = agent?.sessionId ?? "";
	return useMemo(() => {
		if (hostId === undefined || (desktopId === undefined && hostId)) return undefined;
		const context: FileLocationContext = {
			backend: hostId ? { source: "ssh", hostId } : { source: "local" },
			workingDirectory,
		};
		return (file) => {
			const location = typeof file === "string" ? fileLocationFromHref(file) : file;
			if (!location) return null;
			const opens =
				readsHomeFolder(location, context) || locatedFile(location, context);
			return opens
				? () => void openAgentFile(desktopId, location, context, sessionId).catch(console.warn)
				: null;
		};
	}, [desktopId, hostId, workingDirectory, sessionId]);
}
