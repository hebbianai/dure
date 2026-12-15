import { describe, expect, it } from "vitest";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	CHAT_ATTACHMENTS_UNAVAILABLE,
	chatAttachmentTarget,
	presentChatAttachmentFailure,
	sameChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const local: Project = {
	id: "local-project",
	name: "Local",
	path: "/repo",
	kind: "local",
	isRepo: true,
};
const onServer: Project = {
	id: "server-project",
	name: "Server",
	path: "/home/dev/repo",
	kind: "ssh",
	sshHostId: "host-1",
	isRepo: true,
};
const hosts = [{ id: "host-1", name: "devbox" }];
const devbox = { kind: "host", hostId: "host-1", hostName: "devbox" } as const;

describe("where a Chat agent's attachments go", () => {
	it("goes where the agent runs: this computer, or the Host of its server project", () => {
		const chat = (projectId: string) =>
			agentFixture({ projectId, runtimeBinding: undefined });
		const projects = [local, onServer];
		expect(chatAttachmentTarget(chat(local.id), projects, hosts)).toEqual(
			CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
		);
		expect(chatAttachmentTarget(chat(onServer.id), projects, hosts)).toEqual(
			devbox,
		);
	});

	it("takes none for an agent that runs nowhere known, or on a Host no longer registered", () => {
		const chat = (projectId: string) =>
			agentFixture({ projectId, runtimeBinding: undefined });
		expect(chatAttachmentTarget(chat("gone"), [local, onServer], hosts)).toEqual(
			CHAT_ATTACHMENTS_UNAVAILABLE,
		);
		expect(chatAttachmentTarget(chat(onServer.id), [onServer], [])).toEqual(
			CHAT_ATTACHMENTS_UNAVAILABLE,
		);
	});

	it("is the same target only for the same place", () => {
		expect(sameChatAttachmentTarget(devbox, { ...devbox, hostName: "renamed" })).toBe(
			true,
		);
		expect(
			sameChatAttachmentTarget(devbox, { ...devbox, hostId: "host-2" }),
		).toBe(false);
		expect(
			sameChatAttachmentTarget(devbox, CHAT_ATTACHMENTS_ON_THIS_COMPUTER),
		).toBe(false);
		expect(
			sameChatAttachmentTarget(
				CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
				CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
			),
		).toBe(true);
	});
});

describe("a failed save", () => {
	it("names the Host an upload failed to, with the system's words as the cause and no command code", () => {
		const message = t("agents.chat.attachmentUploadFailed", { host: "devbox" });
		expect(
			presentChatAttachmentFailure(
				devbox,
				"dropped_files_remote_directory_create_failed: mktemp: failed to create directory via template '/tmp/dure-drop.XXXXXX': Permission denied",
			),
		).toEqual({
			message,
			cause: "mktemp: failed to create directory via template '/tmp/dure-drop.XXXXXX': Permission denied",
		});
		expect(
			presentChatAttachmentFailure(devbox, "Authentication failed for 'dev'; attempted: ssh-agent (none)"),
		).toEqual({
			message,
			cause: "Authentication failed for 'dev'; attempted: ssh-agent (none)",
		});
		expect(presentChatAttachmentFailure(devbox, "session_file_host_changed")).toEqual({
			message,
		});
	});

	it("says a refused file in its own words, wherever it was going", () => {
		const refused = new ExternalFileDropError("too_many_files");
		expect(presentChatAttachmentFailure(devbox, refused)).toEqual({
			message: t("files.transfer.tooManyFiles"),
		});
		expect(
			presentChatAttachmentFailure(
				CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
				new Error("disk full"),
			),
		).toEqual({ message: "disk full" });
	});
});
