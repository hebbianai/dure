import { agentLocation } from "@/lib/agents/agentHostReferences";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import {
	type DroppedFilePayload,
	ExternalFileDropError,
	describeExternalFileDropError,
	preparedFilePaths,
} from "@/lib/files/externalFileDrop";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import { saveChatAttachments } from "@/lib/ipc";
import type { Agent, Project, SshHostConfig } from "@/types";

/** Where the files attached to a Chat agent's message are saved for its
 * provider to read: with this app's chat attachments on this computer, or
 * uploaded to the SSH Host the agent runs on. `unavailable` where neither
 * is known, such as another computer's conversation. */
export type ChatAttachmentTarget =
	| { readonly kind: "this_computer" }
	| { readonly kind: "host"; readonly hostId: string; readonly hostName: string }
	| { readonly kind: "unavailable" };

export const CHAT_ATTACHMENTS_ON_THIS_COMPUTER = {
	kind: "this_computer",
} as const satisfies ChatAttachmentTarget;

export const CHAT_ATTACHMENTS_UNAVAILABLE = {
	kind: "unavailable",
} as const satisfies ChatAttachmentTarget;

/** Where an Agent's Chat attachments go: where the Agent runs
 * (`agentLocation`). A Host that is no longer registered takes none. */
export function chatAttachmentTarget(
	agent: Pick<Agent, "runtimeBinding" | "projectId">,
	projects: readonly Pick<Project, "id" | "kind" | "sshHostId">[],
	sshHosts: readonly Pick<SshHostConfig, "id" | "name">[],
): ChatAttachmentTarget {
	const location = agentLocation(agent, projects);
	if (!location) return CHAT_ATTACHMENTS_UNAVAILABLE;
	if (location.hostId === undefined) return CHAT_ATTACHMENTS_ON_THIS_COMPUTER;
	const host = sshHosts.find((candidate) => candidate.id === location.hostId);
	return host
		? { kind: "host", hostId: host.id, hostName: host.name }
		: CHAT_ATTACHMENTS_UNAVAILABLE;
}

export function sameChatAttachmentTarget(
	left: ChatAttachmentTarget,
	right: ChatAttachmentTarget,
): boolean {
	return left.kind === "host" && right.kind === "host"
		? left.hostId === right.hostId
		: left.kind === right.kind;
}

/** Saves a message's files at `target` and answers the absolute paths the
 * message references them by. On this computer they go to
 * `<app_root>/chat-attachments/<interactionSessionId>/`, where the
 * conversation reads its thumbnails back; on a Host, each message's files
 * get a fresh private directory there, as quick dispatch and a terminal on
 * that Host take them (`saveSessionFiles`). */
export async function saveChatAttachmentFiles(
	target: Exclude<ChatAttachmentTarget, { kind: "unavailable" }>,
	interactionSessionId: string,
	files: DroppedFilePayload[],
): Promise<string[]> {
	const saved =
		target.kind === "host"
			? await saveSessionFiles(target.hostId, files)
			: await saveChatAttachments(interactionSessionId, files);
	return preparedFilePaths(saved, files.length);
}

/** Why a message's files were not saved: a refused file in its own words;
 * an upload to a Host as a sentence naming the Host, with what failed as
 * the detail. */
export function presentChatAttachmentFailure(
	target: ChatAttachmentTarget,
	cause: unknown,
): ActionErrorPresentation {
	const raw = describeExternalFileDropError(cause, t);
	if (cause instanceof ExternalFileDropError || target.kind !== "host")
		return { message: raw };
	return {
		message: t("agents.chat.attachmentUploadFailed", { host: target.hostName }),
		detail: raw,
	};
}
