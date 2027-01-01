// @vitest-environment jsdom
//
// Files the person brings to a Work conversation's box (#3016): dropped or
// pasted as in a Chat agent's box, or dropped anywhere on the conversation,
// over the real team store and actions, with the workspace's upload stubbed.

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { type ReactNode, useMemo, useSyncExternalStore } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FileDropArea } from "@/components/files/FileDropArea";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import type { TeamCommand, TeamRefused, TeamReply } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamAttachment } from "@/lib/team/teamModel";
import { stubSmallPictureDrawing } from "@/test/smallPictureStub";
import { type PastedFile, pastedFile, pastedPicture, pastedPictureLater, webkitClipboard } from "@/test/webkitPaste";

const ORG = "org-mine";
const GRANTED = ["conversation.read", "message.post", "file.upload"];
const VISIBLE: PageVisibility = { visible: () => true, onChange: () => () => {} };
const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Mine", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [{ kind: "person", id: "prn-me", name: "You", handle: "you" }],
	conversations: [
		{
			conversation: { id: "dm-helper", kind: "channel", visibility: "open", name: "helper", lastSeq: 0 },
			members: ["prn-me"],
			messages: [],
			lastReadSeq: 0,
			granted: GRANTED,
		},
	],
	unsent: [],
};
const HERE = conversationKey(ORG, "dm-helper");

const settle = (ms = 25) => act(async () => void (await new Promise((done) => setTimeout(done, ms))));

function Source({ children, store, actions }: {
	children: ReactNode;
	store: ReturnType<typeof createTeamClientStore>;
	actions: ReturnType<typeof channelsActions>;
}) {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const source = useMemo(() => ({ snapshot: channelsSnapshot(state, ORG, true), actions }), [state, actions]);
	return <TeamChannelsProvider source={source}>{children}</TeamChannelsProvider>;
}

/** The conversation as Work shows it: its messages and its box, in one drop
 * area, over the person's workspace whose uploads `send` answers. */
async function conversation() {
	const host = createFakeTeamHost([SEEDED]);
	const posts: TeamCommand[] = [];
	const passOn = host.client.command.bind(host.client);
	host.client.command = vi.fn(async (organization: string, command: TeamCommand): Promise<TeamReply | TeamRefused> => {
		if (command.do === "post") posts.push(command);
		return passOn(organization, command);
	});
	const send = vi.fn<WorkspaceFiles["send"]>(
		async (_conversation, file): Promise<TeamAttachment> => ({
			id: `att-${file.name}`,
			name: file.name,
			mediaType: file.mediaType,
			bytes: file.bytes.length,
			sha256: "0".repeat(64),
		}),
	);
	const store = createTeamClientStore(host.client, { visibility: VISIBLE });
	await store.start();
	const actions = channelsActions(store, host.client, {
		files: { send, read: vi.fn() } as unknown as WorkspaceFiles,
		show: async () => {},
	});
	render(
		<Source store={store} actions={actions}>
			<FileDropArea>
				<p data-testid="messages">The report is ready.</p>
				<TeamComposer conversation={HERE} granted={GRANTED} placeholder="Write to helper" />
			</FileDropArea>
		</Source>,
	);
	await settle();
	return {
		/** What each upload carried: its name, kind and bytes as text. */
		uploaded: () =>
			send.mock.calls.map(([, file]) => [file.name, file.mediaType, new TextDecoder().decode(file.bytes)]),
		posts,
	};
}

const box = () => screen.getByPlaceholderText("Write to helper") as HTMLTextAreaElement;
const chips = () => [...document.querySelectorAll('[data-slot="attachment-chip"]')].map((chip) => chip.textContent);
const dropping = () => document.querySelector("[data-dropping]") !== null;
const text = (name: string, type: string, words: string) =>
	pastedFile(name, type, [...new TextEncoder().encode(words)]);
const dragged = (files: readonly PastedFile[] = []) => ({ dataTransfer: { types: ["Files"], files, items: [] } });
const send = async () => {
	fireEvent.keyDown(box(), { key: "Enter" });
	await settle();
};

afterEach(() => {
	cleanup();
	useChannelsView.setState(useChannelsView.getInitialState(), true);
	useComposerDrafts.setState(useComposerDrafts.getInitialState(), true);
});

describe("files brought to a Work conversation's box", () => {
	it("a PDF and a picture dropped, a copied PDF and a screenshot pasted: each a chip, all sent with the message", async () => {
		const { uploaded, posts } = await conversation();
		fireEvent.drop(box(), dragged([text("plan.pdf", "application/pdf", "%PDF plan"), text("photo.jpg", "image/jpeg", "jpeg")]));
		await settle();
		// A file copied in Finder or on an iPhone, as WebKit pastes it.
		fireEvent.paste(box(), { clipboardData: webkitClipboard({ files: [text("notes.pdf", "application/pdf", "%PDF notes")] }) });
		await settle();
		fireEvent.paste(box(), pastedPicture());
		await settle();
		expect(chips()).toEqual(["plan.pdf", "photo.jpg", "notes.pdf", "image.png"]);
		expect(box().value).toBe("");

		await send();
		expect(uploaded()).toEqual([
			["plan.pdf", "application/pdf", "%PDF plan"],
			["photo.jpg", "image/jpeg", "jpeg"],
			["notes.pdf", "application/pdf", "%PDF notes"],
			["image.png", "image/png", "ABC"],
		]);
		expect(posts).toHaveLength(1);
		expect(posts[0]).toMatchObject({ attachments: [{ name: "plan.pdf" }, { name: "photo.jpg" }, { name: "notes.pdf" }, { name: "image.png" }] });
		expect(chips()).toEqual([]);
	});

	it("a file dropped anywhere on the conversation goes to the box, which shows it takes them while they are dragged over", async () => {
		await conversation();
		const messages = screen.getByTestId("messages");
		expect(dropping()).toBe(false);
		fireEvent.dragEnter(messages, dragged());
		// Taken here, so that the window never opens it in place of the app.
		expect(fireEvent.dragOver(messages, dragged())).toBe(false);
		expect(dropping()).toBe(true);
		fireEvent.dragLeave(messages, dragged());
		expect(dropping()).toBe(false);

		fireEvent.dragEnter(messages, dragged());
		expect(fireEvent.drop(messages, dragged([text("report.pdf", "application/pdf", "%PDF")]))).toBe(false);
		await settle();
		expect(dropping()).toBe(false);
		expect(chips()).toEqual(["report.pdf"]);
		// The person goes on writing in the box.
		expect(document.activeElement).toBe(box());
		// One dropped on the field itself is taken once.
		fireEvent.drop(box(), dragged([text("second.txt", "text/plain", "two")]));
		await settle();
		expect(chips()).toEqual(["report.pdf", "second.txt"]);
		// Only files: words dragged over it are left to the field.
		const words = { dataTransfer: { types: ["text/plain"], files: [], items: [] } };
		expect(fireEvent.dragOver(messages, words)).toBe(true);
		expect(dropping()).toBe(false);
	});

	it("keeps a copy: a pasted file the system removes after the paste still goes", async () => {
		const { uploaded } = await conversation();
		let removed = false;
		const fromPhone: PastedFile = {
			name: "scan.pdf",
			type: "application/pdf",
			size: 4,
			arrayBuffer: async () => {
				if (removed) throw new DOMException("The requested file could not be read.", "NotReadableError");
				return new TextEncoder().encode("%PDF").buffer;
			},
		};
		fireEvent.paste(box(), { clipboardData: webkitClipboard({ files: [fromPhone] }) });
		await settle();
		removed = true;
		await send();
		expect(uploaded()).toEqual([["scan.pdf", "application/pdf", "%PDF"]]);
	});

	it("holds what a Chat agent's box holds, and says so in its words", async () => {
		const { uploaded } = await conversation();
		const four = ["a", "b", "c", "d"].map((name) => text(`${name}.txt`, "text/plain", name));
		fireEvent.drop(box(), dragged(four));
		await settle();
		fireEvent.drop(box(), dragged([text("e.txt", "text/plain", "e"), text("f.txt", "text/plain", "f")]));
		await settle();
		expect(screen.getByText(t("files.transfer.tooManyFiles"))).toBeTruthy();
		expect(chips()).toEqual(["a.txt", "b.txt", "c.txt", "d.txt"]);
		// Two of one name are kept apart.
		fireEvent.drop(box(), dragged([text("a.txt", "text/plain", "again")]));
		await settle();
		expect(screen.queryByText(t("files.transfer.tooManyFiles"))).toBeNull();
		expect(chips()).toEqual(["a.txt", "b.txt", "c.txt", "d.txt", "a-2.txt"]);
		await send();
		expect(uploaded().map(([name]) => name)).toEqual(["a.txt", "b.txt", "c.txt", "d.txt", "a-2.txt"]);
	});

	it("sends a file still read when Enter was pressed with it, once it is in", async () => {
		const { uploaded, posts } = await conversation();
		const later = pastedPictureLater();
		fireEvent.change(box(), { target: { value: "the screen" } });
		fireEvent.paste(box(), later.paste);
		await send();
		expect(posts).toHaveLength(0);
		later.finish();
		await settle();
		expect(uploaded()).toEqual([["image.png", "image/png", "ABC"]]);
		expect(posts[0]).toMatchObject({ body: "the screen", attachments: [{ name: "image.png" }] });
	});

	it("shows small image thumbnails for pasted and dropped images while non-images stay filename chips", async () => {
		const stub = stubSmallPictureDrawing();
		try {
			await conversation();
			fireEvent.drop(
				box(),
				dragged([
					text("plan.pdf", "application/pdf", "%PDF plan"),
					text("photo.jpg", "image/jpeg", "jpeg"),
				]),
			);
			await settle();
			fireEvent.paste(box(), pastedPicture());

			const photo = await screen.findByRole("img", { name: "photo.jpg" });
			const pasted = await screen.findByRole("img", { name: "image.png" });
			const photoSlot = photo.closest('[data-slot="attachment-picture"]');
			const pastedSlot = pasted.closest('[data-slot="attachment-picture"]');
			expect(photoSlot).not.toBeNull();
			expect(pastedSlot).not.toBeNull();
			expect(photo.getAttribute("title")).toBe("photo.jpg");
			expect(pasted.getAttribute("title")).toBe("image.png");
			expect(chips()).toEqual(["plan.pdf"]);

			// Removing a thumbnail drops only that image.
			expect(
				screen.getAllByRole("button", {
					name: t("agents.chat.attachmentRemove"),
				}),
			).toHaveLength(3);
			fireEvent.click(
				within(pastedSlot as HTMLElement).getByRole("button", {
					name: t("agents.chat.attachmentRemove"),
				}),
			);
			expect(screen.queryByRole("img", { name: "image.png" })).toBeNull();
			expect(screen.getByRole("img", { name: "photo.jpg" })).toBeTruthy();
			expect(chips()).toEqual(["plan.pdf"]);
		} finally {
			stub.restore();
		}
	});
});
