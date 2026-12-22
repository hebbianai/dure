import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	followProviderConversationTranscript,
	listConversations,
	providerConversationMetadata,
	readProviderConversationTranscript,
	sshListConversations,
} from "./conversations";
import {
	getProviderConversationRecord,
	getRemoteProviderConversationRecord,
	listProviderConversationRecords,
	listRemoteProviderConversationRecords,
} from "@/lib/ipc/sessions";

vi.mock("@tauri-apps/api/core", () => ({
	invoke: vi.fn(),
	Channel: class {
		onmessage: (message: unknown) => void = () => {};
	},
}));

const invokeMock = vi.mocked(invoke);
const credentialProfile = {
	referenceId: "account-work",
	directory: "/private/accounts/codex-work",
};

beforeEach(() => {
	invokeMock.mockReset().mockResolvedValue([]);
});

describe("conversation credential profile IPC", () => {
	it("batches exact provider title targets without frontend Agent ids", async () => {
		await providerConversationMetadata([
			{
				provider: "codex",
				conversationId: "conversation-1",
				cwd: "/repo",
				credentialProfile,
			},
		]);

		expect(invokeMock).toHaveBeenCalledWith("provider_conversation_metadata", {
			targets: [
				{
					provider: "codex",
					conversationId: "conversation-1",
					cwd: "/repo",
					credentialProfile,
				},
			],
		});
	});

	it("reads one exact provider transcript", async () => {
		await readProviderConversationTranscript("codex", "conversation-1");

		expect(invokeMock).toHaveBeenCalledWith(
			"read_provider_conversation_transcript",
			{
				provider: "codex",
				conversationId: "conversation-1",
			},
		);
	});

	it("asks for the tool calls only when the caller does", async () => {
		await readProviderConversationTranscript("claude", "conversation-1", {
			includeTools: true,
		});

		expect(invokeMock).toHaveBeenCalledWith(
			"read_provider_conversation_transcript",
			{
				provider: "claude",
				conversationId: "conversation-1",
				includeTools: true,
			},
		);
	});

	it("asks for the older page that ends at an earlier read's cursor", async () => {
		await readProviderConversationTranscript("claude", "conversation-1", {
			includeTools: true,
			before: 4096,
		});

		expect(invokeMock).toHaveBeenCalledWith(
			"read_provider_conversation_transcript",
			{
				provider: "claude",
				conversationId: "conversation-1",
				includeTools: true,
				before: 4096,
			},
		);
	});

	it("asks for what was appended since an earlier read's newer cursor", async () => {
		const after = { offset: 8192, file: "0123456789abcdef" };
		await readProviderConversationTranscript("claude", "conversation-1", {
			includeTools: true,
			after,
		});

		expect(invokeMock).toHaveBeenCalledWith(
			"read_provider_conversation_transcript",
			{
				provider: "claude",
				conversationId: "conversation-1",
				includeTools: true,
				after,
			},
		);
	});

	it("follows a transcript's changes until the follow ends", async () => {
		invokeMock.mockResolvedValueOnce(3).mockResolvedValueOnce(7);
		const onMessage = vi.fn();
		const end = await followProviderConversationTranscript(
			"claude",
			"conversation-1",
			onMessage,
		);
		expect(invokeMock.mock.calls[0]).toEqual(["transcript_follow_page"]);
		const [, request] = invokeMock.mock.calls[1] as [
			string,
			{ onMessage: { onmessage(message: unknown): void } },
		];
		// The follow carries this page's generation.
		expect(invokeMock).toHaveBeenCalledWith(
			"follow_provider_conversation_transcript",
			{
				page: 3,
				provider: "claude",
				conversationId: "conversation-1",
				onMessage: request.onMessage,
			},
		);
		request.onMessage.onmessage({ kind: "changed" });
		request.onMessage.onmessage({ kind: "replaced" });
		// A message this client does not know is not passed on.
		request.onMessage.onmessage({ kind: "rotated" });
		expect(onMessage.mock.calls).toEqual([
			[{ kind: "changed" }],
			[{ kind: "replaced" }],
		]);

		invokeMock.mockResolvedValueOnce(undefined);
		end();
		end();
		expect(invokeMock).toHaveBeenCalledTimes(3);
		expect(invokeMock).toHaveBeenLastCalledWith(
			"unfollow_provider_conversation_transcript",
			{ followId: 7 },
		);
		request.onMessage.onmessage({ kind: "changed" });
		expect(onMessage).toHaveBeenCalledTimes(2);
	});

	it("titles an unnamed conversation by its message, without the dure send header", async () => {
		invokeMock.mockResolvedValue([
			{ id: "one", title: "[dure send · from lead] Check the links.", mtime: 1 },
		]);
		const titled = [{ id: "one", title: "Check the links.", mtime: 1 }];
		expect(await listConversations("/workspace", "codex")).toEqual(titled);
		expect(
			await sshListConversations({ cwd: "/workspace", provider: "claude" }),
		).toEqual(titled);
		expect(await listProviderConversationRecords()).toEqual(titled);
		expect(
			await listRemoteProviderConversationRecords("host-1", {
				host: "remote.test",
				user: "agent",
				port: 22,
			}),
		).toEqual(titled);
		invokeMock.mockResolvedValue({
			id: "one",
			title: "[dure send · from lead] Check the links.",
			mtime: 1,
		});
		expect(await getProviderConversationRecord("claude", "one")).toEqual(
			titled[0],
		);
		expect(
			await getRemoteProviderConversationRecord(
				"host-1",
				{ host: "remote.test", user: "agent", port: 22 },
				"claude",
				"one",
			),
		).toEqual(titled[0]);
	});

	it("shows the turns of both discovery reads in the sender's own words", async () => {
		const read = (text: string) => [
			{ id: "one", title: "Links", recentTurns: [{ role: "user", text }] },
		];
		invokeMock.mockResolvedValue(
			read("[dure send · from lead] Check the links.\n\nThen the images."),
		);
		const shown = read("Check the links.\n\nThen the images.");
		expect(await listProviderConversationRecords()).toEqual(shown);
		expect(
			await listRemoteProviderConversationRecords("host-1", {
				host: "remote.test",
				user: "agent",
				port: 22,
			}),
		).toEqual(shown);
	});

	it("passes the selected local profile as one typed value", async () => {
		await listConversations("/workspace", "codex", credentialProfile);

		expect(invokeMock).toHaveBeenCalledWith("list_conversations", {
			cwd: "/workspace",
			provider: "codex",
			credentialProfile,
		});
	});

	it("passes the selected remote profile without exposing an absolute path", async () => {
		const remoteProfile = {
			referenceId: "account-work",
			directory: ".dure/accounts/claude-work",
		};
		await sshListConversations({
			connectOpts: {
				host: "remote.test",
				user: "agent",
				port: 22,
			},
			cwd: "/workspace",
			provider: "claude",
			credentialProfile: remoteProfile,
		});

		expect(invokeMock).toHaveBeenCalledWith("ssh_list_conversations", {
			id: null,
			opts: {
				host: "remote.test",
				user: "agent",
				port: 22,
			},
			cwd: "/workspace",
			provider: "claude",
			credentialProfile: remoteProfile,
		});
	});

	it("sends the canonical provider default explicitly", async () => {
		await listConversations("/workspace", "codex");

		expect(invokeMock).toHaveBeenCalledWith("list_conversations", {
			cwd: "/workspace",
			provider: "codex",
			credentialProfile: null,
		});
	});
});
