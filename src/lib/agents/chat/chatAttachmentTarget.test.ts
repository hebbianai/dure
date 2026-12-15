import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	CHAT_ATTACHMENTS_UNAVAILABLE,
	chatAttachmentTarget,
	presentChatAttachmentFailure,
	sameChatAttachmentTarget,
	saveChatAttachmentFiles,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import { saveChatAttachments } from "@/lib/ipc";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import { agentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

vi.mock("@/lib/ipc", () => ({ saveChatAttachments: vi.fn() }));
vi.mock("@/lib/files/sessionFileTransfer", () => ({ saveSessionFiles: vi.fn() }));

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
const files = [
	{ fileName: "before.png", dataB64: "AQI=" },
	{ fileName: "build.log", dataB64: "Aw==" },
];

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

describe("saving a Chat message's files", () => {
	beforeEach(() => {
		vi.mocked(saveChatAttachments).mockReset();
		vi.mocked(saveSessionFiles).mockReset();
	});

	it("keeps them with this app's chat attachments on this computer", async () => {
		vi.mocked(saveChatAttachments).mockResolvedValue([
			"/home/a/.dure/chat-attachments/interaction-1/0-before.png",
			"/home/a/.dure/chat-attachments/interaction-1/1-build.log",
		]);
		await expect(
			saveChatAttachmentFiles(CHAT_ATTACHMENTS_ON_THIS_COMPUTER, "interaction-1", files),
		).resolves.toHaveLength(2);
		expect(saveChatAttachments).toHaveBeenCalledWith("interaction-1", files);
		expect(saveSessionFiles).not.toHaveBeenCalled();
	});

	it("uploads them to the agent's Host and answers their paths there", async () => {
		const paths = ["/tmp/dure-drop-1/before.png", "/tmp/dure-drop-1/build.log"];
		vi.mocked(saveSessionFiles).mockResolvedValue(paths);
		await expect(
			saveChatAttachmentFiles(devbox, "interaction-1", files),
		).resolves.toEqual(paths);
		expect(saveSessionFiles).toHaveBeenCalledWith("host-1", files);
		expect(saveChatAttachments).not.toHaveBeenCalled();
	});

	it("refuses an answer that is not one absolute path per file", async () => {
		vi.mocked(saveSessionFiles).mockResolvedValue(["relative/before.png"]);
		await expect(
			saveChatAttachmentFiles(devbox, "interaction-1", files),
		).rejects.toBeInstanceOf(ExternalFileDropError);
	});
});

describe("a failed save", () => {
	it("names the Host an upload failed to and keeps what failed as the detail", () => {
		expect(
			presentChatAttachmentFailure(devbox, "ssh: Connection refused"),
		).toEqual({
			message: t("agents.chat.attachmentUploadFailed", { host: "devbox" }),
			detail: "ssh: Connection refused",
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
