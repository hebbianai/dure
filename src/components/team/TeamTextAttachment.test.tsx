// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { t } from "@/lib/i18n";
import { bytesToBase64 } from "@/lib/platform/base64";
import {
	conversationKey,
	type TeamAttachment,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamPrincipal,
} from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";

vi.mock("@/components/editor/LazyCodeEditor", () => ({
	LazyCodeEditor: ({ value, fileName }: { value: string; fileName: string }) => (
		<pre data-testid="code-editor" data-file={fileName}>
			{value}
		</pre>
	),
}));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const MINA: TeamPrincipal = { kind: "person", id: "mina", name: "Mina", handle: "mina" };
const THEO: TeamPrincipal = { kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" };
const C = conversationKey("o", "c");
const GRANTED = ["message.post"];

function snapshot(): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: [{ id: "o", name: "Mina", personal: true, granted: [] }],
		organizationMembers: new Map([["o", ["mina", "theo"]]]),
		directory: new Map([
			["mina", MINA],
			["theo", THEO],
		]),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "dm", visibility: "private", lastSeq: 1 },
						lastReadSeq: 1,
						unread: 0,
						mentions: 0,
						granted: GRANTED,
					},
				],
			],
		]),
		members: new Map([[C, ["mina", "theo"]]]),
		messages: new Map([[C, []]]),
		milestones: new Map(),
	};
}

const encode = (text: string) => new TextEncoder().encode(text);

function attachment(id: string, name: string, bytes: number): TeamAttachment {
	return { id, name, mediaType: "text/plain", bytes, sha256: "0".repeat(64) };
}

/** A message from Theo carrying `files`, whose bytes `contents` holds by
 * name; a name it lacks cannot be read. */
function show(files: TeamAttachment[], contents: Record<string, Uint8Array>, whole = true) {
	const read = (name: string) => {
		const bytes = contents[name];
		if (!bytes) throw new Error("team_files_unsupported");
		return bytes;
	};
	const actions = {
		readAttachmentHead: vi.fn(async (_c: unknown, file: TeamAttachment) => ({ bytes: read(file.name), whole })),
		readAttachment: vi.fn(async (_c: unknown, file: TeamAttachment) => ({
			mime: "text/plain",
			dataB64: bytesToBase64(read(file.name)),
		})),
		openAttachment: vi.fn(async () => {}),
	} as unknown as TeamChannelsActions;
	const message: TeamMessage = {
		id: "c:1",
		conversation: "c",
		seq: 1,
		author: "theo",
		body: "The notes and the code.",
		mentions: [],
		clientId: "x",
		createdAtMs: 0,
		replies: 0,
		attachments: files,
	};
	render(
		<TeamChannelsProvider source={{ snapshot: snapshot(), actions }}>
			<TeamMessageRow
				conversation={C}
				message={message}
				grouped={false}
				granted={GRANTED}
				inThread={false}
				onOpenThread={vi.fn()}
			/>
		</TeamChannelsProvider>,
	);
	return actions;
}

const cards = () => document.querySelectorAll('[data-slot="text-attachment"]');

describe("a text file a message carries", () => {
	it("shows a Markdown file's first lines as a message reads them, and its HTML as the text it is", async () => {
		const notes = "# Plan\n\n**Ship** it, see [the policy](https://example.com/policy).\n\n<b>raw</b> <script>alert(1)</script>\n";
		show([attachment("n", "notes.md", encode(notes).length)], { "notes.md": encode(notes) });
		await vi.waitFor(() => expect(cards()).toHaveLength(1));
		const card = cards()[0] as HTMLElement;
		expect(within(card).getByText("notes.md")).toBeTruthy();
		const lines = card.querySelector('[data-slot="text-attachment-lines"]') as HTMLElement;
		expect(within(lines).getByRole("heading", { name: "Plan" })).toBeTruthy();
		expect(lines.querySelector("strong")?.textContent).toBe("Ship");
		expect(within(lines).getByText("the policy")).toBeTruthy();
		expect(lines.querySelector("script, b")).toBeNull();
		expect(lines.textContent).toContain("<script>alert(1)</script>");
		// It all fits: nothing more to show.
		expect(screen.queryByRole("button", { name: t("team.attachment.showMore") })).toBeNull();
	});

	it("shows a code file's first ten lines, and Show more opens all of it in the viewer", async () => {
		const code = Array.from({ length: 30 }, (_, index) => `const line${index + 1} = ${index + 1};`).join("\n");
		show([attachment("m", "main.ts", encode(code).length)], { "main.ts": encode(code) });
		const more = await screen.findByRole("button", { name: t("team.attachment.showMore") });
		const lines = document.querySelector('[data-slot="text-attachment-lines"] pre') as HTMLElement;
		expect(lines.textContent).toContain("const line10 = 10;");
		expect(lines.textContent).not.toContain("const line11 = 11;");
		fireEvent.click(more);
		const viewer = await screen.findByRole("dialog");
		expect(within(viewer).getByText("main.ts")).toBeTruthy();
		const editor = await within(viewer).findByTestId("code-editor");
		expect(editor.dataset.file).toBe("main.ts");
		expect(editor.textContent).toContain("const line30 = 30;");
		expect(viewer.querySelector('[data-slot="text-viewer-cut"]')).toBeNull();
	});

	it("says the viewer shows only the first 64 KB of a longer file", async () => {
		const log = Array.from({ length: 40 }, (_, index) => `step ${index + 1}`).join("\n");
		show([attachment("l", "build.log", 200_000)], { "build.log": encode(log) }, false);
		fireEvent.click(await screen.findByRole("button", { name: t("team.attachment.showMore") }));
		const viewer = await screen.findByRole("dialog");
		expect(await within(viewer).findByText(t("files.message.cut", { size: formatBytes(64 * 1024) }))).toBeTruthy();
	});

	it("steps from one text file to the next in the viewer", async () => {
		const first = Array.from({ length: 12 }, (_, index) => `first ${index + 1}`).join("\n");
		const second = "second file";
		show(
			[attachment("a", "a.txt", encode(first).length), attachment("b", "b.txt", encode(second).length)],
			{ "a.txt": encode(first), "b.txt": encode(second) },
		);
		fireEvent.click(await screen.findByRole("button", { name: t("team.attachment.showMore") }));
		const viewer = await screen.findByRole("dialog");
		expect(await within(viewer).findByText(/first 12/)).toBeTruthy();
		fireEvent.click(within(viewer).getByRole("button", { name: t("agents.chat.image.next") }));
		expect(await within(viewer).findByText("second file")).toBeTruthy();
	});

	it("keeps the chip for a file whose first bytes are not text, or cannot be read", async () => {
		const binary = new Uint8Array([0x41, 0x00, 0x42]);
		const actions = show([attachment("x", "data.txt", 3), attachment("y", "away.md", 10)], { "data.txt": binary });
		await vi.waitFor(() => expect(actions.readAttachmentHead).toHaveBeenCalledTimes(2));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(cards()).toHaveLength(0);
		expect(screen.getByText("data.txt")).toBeTruthy();
		expect(screen.getByText("away.md")).toBeTruthy();
	});
});
