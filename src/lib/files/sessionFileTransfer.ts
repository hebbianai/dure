import type { ChatAttachmentTarget } from "@/lib/agents/chat/chatAttachmentTarget";
import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import {
	type DroppedFilePayload,
	preparedFilePaths,
} from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import {
	prepareTrustedSshTarget,
	routeSessionFiles,
	saveChatAttachments,
	saveTempFiles,
	uploadSshFilesToTempDirectory,
} from "@/lib/ipc";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";

/** Why a session's route refused its files, as the person reads it. A code
 * that is not here is an internal failure and stays as it was thrown. */
const ROUTE_REFUSALS: readonly (readonly [code: RegExp, message: string])[] = [
	[/session_file_remote_update_required/, "files.transfer.remoteUpdateRequired"],
	[
		/session_file_(ssh|session|process)_changed/,
		"files.transfer.sessionChanged",
	],
	[/session_file_process_unavailable/, "files.transfer.processUnavailable"],
	[
		/session_file_ssh_(options|remote_command)_unsupported/,
		"files.transfer.sshRouteUnsupported",
	],
	[
		/session_file_ssh_transfer_unsupported/,
		"files.transfer.sshTransferUnsupported",
	],
];

async function routePreparedFiles(
	request: Parameters<typeof routeSessionFiles>[0],
) {
	try {
		return await routeSessionFiles(request);
	} catch (cause) {
		const refusal = ROUTE_REFUSALS.find(([code]) => code.test(String(cause)));
		throw refusal ? new Error(t(refusal[1])) : cause;
	}
}

/** The receiving session's host determines where its file references resolve.
 * Each native save/upload creates a fresh private directory and never replaces
 * a user file. Answers one checked path per file (`preparedFilePaths`): this
 * computer's in its own form, a Host's starting with `/`. */
export async function saveSessionFiles(
	hostId: string | undefined,
	files: DroppedFilePayload[],
	session?: { sessionId: string; workspaceId: string; terminalEpoch: string },
): Promise<string[]> {
	if (hostId === undefined) {
		const paths = await saveTempFiles(files);
		return preparedFilePaths(
			session ? await routePreparedFiles({ ...session, paths }) : paths,
			files.length,
			"this_computer",
		);
	}
	return preparedFilePaths(
		await saveOnHost(hostId, files, session),
		files.length,
		"server",
	);
}

/** Uploads files to a Host, pinning its server key at this transfer
 * boundary, and routes them to the session when one is given. */
async function saveOnHost(
	hostId: string,
	files: DroppedFilePayload[],
	session?: { sessionId: string; workspaceId: string; terminalEpoch: string },
): Promise<string[]> {
	const host = useStore
		.getState()
		.sshHosts.find((candidate) => candidate.id === hostId);
	if (!host) throw new Error(t("common.hostNotFound"));
	const expected = {
		...host,
		credential: host.credential ? { ...host.credential } : undefined,
	};
	const {
		schemaVersion: _version,
		hostId: _hostId,
		...opts
	} = await prepareTrustedSshTarget([expected], hostId);
	const current = useStore
		.getState()
		.sshHosts.find((candidate) => candidate.id === hostId);
	if (!sameSshHostOperationalIdentity(current, expected))
		throw new Error("session_file_host_changed");
	const paths = await uploadSshFilesToTempDirectory(opts, files);
	if (!session) return paths;
	if (
		!sameSshHostOperationalIdentity(
			useStore.getState().sshHosts.find((candidate) => candidate.id === hostId),
			expected,
		)
	)
		throw new Error("session_file_host_changed");
	const routed = await routePreparedFiles({ ...session, paths, opts });
	if (
		!sameSshHostOperationalIdentity(
			useStore.getState().sshHosts.find((candidate) => candidate.id === hostId),
			expected,
		)
	)
		throw new Error("session_file_host_changed");
	return routed;
}

/** Saves files where one terminal session's program reads them, the way a
 * paste or drop into its terminal does: staged on the binding's Host, then
 * routed to the session's process for this terminal generation. */
export function saveTerminalSessionFiles(
	binding: Pick<
		HmuxPaneBindingV1,
		"source" | "hostId" | "sessionId" | "workspaceId"
	>,
	terminalEpoch: string,
	files: DroppedFilePayload[],
): Promise<string[]> {
	return saveSessionFiles(
		binding.source === "local" ? undefined : binding.hostId,
		files,
		{
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
			terminalEpoch,
		},
	);
}

/** Saves the files a person attached to a message for one terminal session
 * where its program reads them and the app can show them again. A local
 * session's are kept with the app's chat attachments (`<app_root>/
 * chat-attachments/`, which the conversation reads its thumbnails from), in
 * a directory of their own for this message, then routed to the session for
 * its terminal generation as a paste into its terminal is. A remote one's
 * are saved on its Host (`saveTerminalSessionFiles`), where the app cannot
 * read them back. */
export async function saveTerminalSessionAttachments(
	binding: Pick<
		HmuxPaneBindingV1,
		"source" | "hostId" | "sessionId" | "workspaceId"
	>,
	terminalEpoch: string,
	files: DroppedFilePayload[],
): Promise<string[]> {
	if (binding.source !== "local")
		return saveTerminalSessionFiles(binding, terminalEpoch, files);
	const paths = await saveChatAttachments(
		`native-${crypto.randomUUID()}`,
		files,
	);
	return preparedFilePaths(
		await routePreparedFiles({
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
			terminalEpoch,
			paths,
		}),
		files.length,
		"this_computer",
	);
}

/** Saves the files a person attached to a Chat agent's message where its
 * provider reads them (`ChatAttachmentTarget`) and answers the absolute paths
 * the message references them by. On this computer they are kept with the
 * app's chat attachments (`<app_root>/chat-attachments/
 * <interactionSessionId>/`), where the conversation reads its thumbnails
 * back. On a Host each message's files get a fresh private directory there,
 * as quick dispatch and a terminal on that Host take them, and the Host's
 * answer must be one absolute path per file. */
export async function saveChatSessionAttachments(
	target: Exclude<ChatAttachmentTarget, { kind: "unavailable" }>,
	interactionSessionId: string,
	files: DroppedFilePayload[],
): Promise<string[]> {
	if (target.kind === "this_computer")
		return preparedFilePaths(
			await saveChatAttachments(interactionSessionId, files),
			files.length,
			"this_computer",
		);
	return saveSessionFiles(target.hostId, files);
}
