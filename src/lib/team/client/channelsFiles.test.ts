import { describe, expect, it, vi } from "vitest";
import { bytesToBase64 } from "@/lib/platform/base64";
import { type ChannelsFiles, channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import type { TeamCommand, TeamRefused, TeamReply } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import { conversationKey, type TeamAttachment, type TeamDraftFile } from "@/lib/team/teamModel";

const VISIBLE: PageVisibility = { visible: () => true, onChange: () => () => {} };

const SEEDED: FakeOrganization = {
	workspace: { id: "org-mine", name: "Mine", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [{ kind: "person", id: "prn-me", name: "You", handle: "you" }],
	conversations: [
		{
			conversation: { id: "plans", kind: "channel", visibility: "open", name: "plans", lastSeq: 0 },
			members: ["prn-me"],
			messages: [],
			lastReadSeq: 0,
			granted: ["conversation.read", "message.post", "file.upload"],
		},
	],
	unsent: [],
};

const PLANS = conversationKey("org-mine", "plans");

const sentAs = (name: string, id = `att-${name}`): TeamAttachment => ({
	id,
	name,
	mediaType: "text/plain",
	bytes: 5,
	sha256: "0".repeat(64),
});

function fileOf(name: string, text: string): TeamDraftFile {
	const bytes = new TextEncoder().encode(text);
	return { fileName: name, mediaType: "text/markdown", bytes: bytes.length, dataB64: bytesToBase64(bytes) };
}

/** The person's workspace, whose posts are kept as they are sent, and a way
 * for files whose answers each test gives. */
async function workspace(files?: Partial<WorkspaceFiles>, show = vi.fn<ChannelsFiles["show"]>(async () => {})) {
	const host = createFakeTeamHost([SEEDED]);
	const posts: TeamCommand[] = [];
	const passOn = host.client.command.bind(host.client);
	host.client.command = vi.fn(async (organization: string, command: TeamCommand): Promise<TeamReply | TeamRefused> => {
		if (command.do === "post") posts.push(command);
		return passOn(organization, command);
	});
	const store = createTeamClientStore(host.client, { visibility: VISIBLE });
	await store.start();
	const way = files && { files: files as WorkspaceFiles, show };
	return { store, posts, show, actions: channelsActions(store, host.client, way) };
}

describe("files in a conversation of the person's workspace", () => {
	it("are sent before the post, in the order picked, and the post carries them", async () => {
		const send = vi.fn<WorkspaceFiles["send"]>(async (_conversation, file) => sentAs(file.name));
		const { actions, posts } = await workspace({ send });
		const outcome = await actions.post(PLANS, {
			body: "the plan",
			mentions: [],
			files: [fileOf("plan.md", "# one"), fileOf("notes.md", "# two")],
		});
		expect(outcome.taken).toBe(true);
		expect(send.mock.calls.map(([conversation, file]) => [conversation, file.name, new TextDecoder().decode(file.bytes)])).toEqual([
			["plans", "plan.md", "# one"],
			["plans", "notes.md", "# two"],
		]);
		const [post] = posts;
		// Each named by the post, so a try again sends the same file.
		expect(send.mock.calls.map(([, file]) => file.clientId)).toEqual([
			`${post && "clientId" in post ? post.clientId : ""}-f0`,
			`${post && "clientId" in post ? post.clientId : ""}-f1`,
		]);
		expect(post).toMatchObject({ do: "post", body: "the plan", attachments: [sentAs("plan.md"), sentAs("notes.md")] });
	});

	it("hold the post back when one is refused, and say why", async () => {
		const send = vi.fn<WorkspaceFiles["send"]>(async () => ({ refused: { reason: "invalid_file.path" } }));
		const { actions, posts } = await workspace({ send });
		const outcome = await actions.post(PLANS, { body: "see", mentions: [], files: [fileOf("a.md", "x")] });
		expect(outcome).toEqual({ taken: false, notice: { reason: "invalid_file.path" } });
		expect(posts).toEqual([]);
	});

	it("go again as they are when a message that did not go out carried them", async () => {
		const send = vi.fn<WorkspaceFiles["send"]>();
		const { actions, posts } = await workspace({ send });
		const kept = sentAs("kept.md", "att-kept");
		const again: TeamDraftFile = { fileName: "kept.md", mediaType: "text/plain", bytes: 5, sent: kept };
		expect((await actions.post(PLANS, { body: "again", mentions: [], files: [again] })).taken).toBe(true);
		expect(send).not.toHaveBeenCalled();
		expect(posts[0]).toMatchObject({ attachments: [kept] });
	});

	it("are refused, unread, past what a message or a workspace takes, or where none are kept", async () => {
		const send = vi.fn<WorkspaceFiles["send"]>();
		const { actions } = await workspace({ send });
		const eleven = Array.from({ length: 11 }, (_, at) => fileOf(`${at}.md`, "x"));
		expect(await actions.post(PLANS, { body: "", mentions: [], files: eleven })).toEqual({
			taken: false,
			notice: { reason: "too_many_attachments" },
		});
		const huge: TeamDraftFile = { ...fileOf("huge.bin", "x"), bytes: 32 * 1024 * 1024 + 1 };
		expect(await actions.post(PLANS, { body: "", mentions: [], files: [huge] })).toEqual({
			taken: false,
			notice: { reason: "invalid_file.too_large" },
		});
		expect(send).not.toHaveBeenCalled();
		const elsewhere = await workspace();
		expect(await elsewhere.actions.post(PLANS, { body: "", mentions: [], files: [fileOf("a.md", "x")] })).toEqual({
			taken: false,
			notice: { reason: "files" },
		});
	});

	it("are read one at a time, each by the message that carries it", async () => {
		let release: () => void = () => {};
		const held = new Promise<void>((resolve) => {
			release = resolve;
		});
		const read = vi.fn<WorkspaceFiles["read"]>(async ({ seq }) => {
			if (seq === 1) await held;
			return new Uint8Array([seq]);
		});
		const { actions } = await workspace({ read });
		const first = actions.readAttachment(PLANS, sentAs("one.png"), 1);
		const second = actions.readAttachment(PLANS, sentAs("two.png"), 2);
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		await Promise.resolve();
		expect(read).toHaveBeenCalledTimes(1);
		release();
		expect(await first).toEqual({ mime: "text/plain", dataB64: "AQ==" });
		expect(await second).toEqual({ mime: "text/plain", dataB64: "Ag==" });
		expect(read.mock.calls.map(([where]) => where)).toEqual([
			{ conversation: "plans", seq: 1 },
			{ conversation: "plans", seq: 2 },
		]);
	});

	it("open through the way the view shows them, and one refused is not shown", async () => {
		const read = vi.fn<WorkspaceFiles["read"]>(async ({ seq }) =>
			seq === 3 ? { refused: { reason: "not_found" } } : new Uint8Array([7]),
		);
		const { actions, show } = await workspace({ read });
		const report = sentAs("report.md");
		await actions.openAttachment(PLANS, report, 2);
		expect(show).toHaveBeenCalledWith(report, new Uint8Array([7]));
		await expect(actions.openAttachment(PLANS, report, 3)).rejects.toThrow("not_found");
		expect(show).toHaveBeenCalledTimes(1);
	});

	it("are offered to the person only where the workspace keeps them", async () => {
		const { store } = await workspace();
		const granted = (takesFiles: boolean) =>
			channelsSnapshot(store.getState(), "org-mine", takesFiles).conversations.get("org-mine")?.[0]?.granted;
		expect(granted(false)).not.toContain("file.upload");
		expect(granted(true)).toContain("file.upload");
	});
});
