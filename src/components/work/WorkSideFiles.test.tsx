// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkSideFiles } from "@/components/work/WorkSideFiles";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { TEXT_PREVIEW_BYTES } from "@/lib/files/textPreview";
import { t } from "@/lib/i18n";
import { bytesToBase64 } from "@/lib/platform/base64";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import {
	conversationKey,
	type TeamAttachment,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamChannelsSource,
	type TeamMessage,
} from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	openExternalUrl: vi.fn(),
	readAttachment: vi.fn<
		(
			conversation: unknown,
			attachment: TeamAttachment,
			seq: number,
		) => Promise<{ mime: string; dataB64: string }>
	>(),
	readAttachmentHead: vi.fn<
		(
			conversation: unknown,
			attachment: TeamAttachment,
			seq: number,
			limit: number,
		) => Promise<{ bytes: Uint8Array; whole: boolean }>
	>(),
	openAttachment: vi.fn<() => Promise<void>>(),
}));

vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: (url: string) => mocks.openExternalUrl(url),
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: () => <div data-testid="work-session" />,
}));

vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({
		items,
	}: {
		items: { key: string; content: ReactNode }[];
	}) => items.map((item) => <div key={item.key}>{item.content}</div>),
}));

vi.mock("@/components/editor/LazyCodeEditor", () => ({
	LazyCodeEditor: ({
		value,
		fileName,
		readOnly,
		wordWrap,
	}: {
		value: string;
		fileName: string;
		readOnly?: boolean;
		wordWrap?: boolean;
	}) => (
		<pre
			data-testid="code-editor"
			data-file={fileName}
			data-readonly={String(readOnly)}
			data-wordwrap={String(wordWrap)}
		>
			{value}
		</pre>
	),
}));

const ORG = "org-1";
const CONV_ID = "dm-login-fix";
const CONV_KEY = conversationKey(ORG, CONV_ID);

const encode = (text: string) => new TextEncoder().encode(text);

// Minimal valid 1x1 PNG header + body bytes for inlineImage validation.
const VALID_PNG_BYTES = new Uint8Array([
	0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d,
	0x49, 0x48, 0x44, 0x52,
]);

const project: Project = {
	id: "proj-dure",
	name: "dure",
	kind: "local",
	path: "/work/dure",
	isRepo: true,
};

const agent: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: project.id,
	sessionId: "sess-a",
	sessionKind: "pty",
	worktreePath: "/work/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
};

const NOTES_TEXT = [
	"# Release 0.2.154",
	"",
	"**Ship** sign-in recovery with <script>alert(1)</script>.",
	"- Clear stale refresh cookies.",
	"- Surface a plain notice.",
	"- Add regression tests.",
	"- Line 7 forces Show more.",
	"- Line 8 confirms full viewer.",
].join("\n");

const LOG_TEXT = Array.from(
	{ length: 10 },
	(_, index) =>
		`18:30:1${index}.000 INFO auth.refresh line=${index + 1} detail=unwrapped_long_token_refresh_diagnostic_payload`,
).join("\n");

const CODE_TEXT = [
	"export function clearRefreshToken(sessionId: string): boolean {",
	"\treturn sessionId.trim().length > 0;",
	"}",
].join("\n");

const HTML_TEXT = [
	"<!doctype html>",
	"<html><head><style>body{margin:0;font-family:sans-serif}</style><script>console.log('blocked')</script></head>",
	"<body><h1>Build Summary</h1><p>All checks passed.</p></body></html>",
].join("");

const HTML_FULL_TEXT = [
	"<!doctype html>",
	"<html><head><style>body{margin:0;font-family:sans-serif}</style></head>",
	"<body><h1>Build Summary</h1><p>Full report footer.</p></body></html>",
].join("");

const notesFile: TeamAttachment = {
	id: "file-notes",
	name: "release-notes.md",
	mediaType: "text/plain",
	bytes: encode(NOTES_TEXT).length,
	sha256: "a".repeat(64),
};

const traceFile: TeamAttachment = {
	id: "file-trace",
	name: "auth-trace.log",
	mediaType: "text/plain",
	bytes: encode(LOG_TEXT).length,
	sha256: "b".repeat(64),
};

const codeFile: TeamAttachment = {
	id: "file-code",
	name: "tokens.ts",
	mediaType: "text/plain",
	bytes: encode(CODE_TEXT).length,
	sha256: "c".repeat(64),
};

const imageFile: TeamAttachment = {
	id: "file-shot",
	name: "capture.png",
	mediaType: "image/png",
	bytes: VALID_PNG_BYTES.length,
	sha256: "d".repeat(64),
};

const htmlFile: TeamAttachment = {
	id: "file-html",
	name: "summary-report.html",
	mediaType: "text/plain",
	bytes: encode(HTML_TEXT).length,
	sha256: "e".repeat(64),
};

function buildSource(extraAttachments: TeamAttachment[] = []) {
	const messages: TeamMessage[] = [
		{
			id: "m-1",
			conversation: CONV_ID,
			seq: 1,
			author: "prn-agent",
			createdAtMs: Date.now() - 60_000,
			body: "Trace from https://github.com/hebbianai/dure/issues/412.",
			mentions: [],
			clientId: "cid-1",
			replies: 0,
			shownAs: "agent",
			reactions: [],
			attachments: [traceFile],
		},
		{
			id: "m-2",
			conversation: CONV_ID,
			seq: 2,
			author: "prn-agent",
			createdAtMs: Date.now() - 10_000,
			body: "Drafted notes in https://github.com/hebbianai/dure/pull/418.",
			mentions: [],
			clientId: "cid-2",
			replies: 0,
			shownAs: "agent",
			reactions: [],
			attachments: [notesFile, ...extraAttachments],
		},
	];
	const snapshot: TeamChannelsSnapshot = {
		organizations: [
			{
				id: ORG,
				name: "Personal",
				personal: true,
				granted: ["organization.read"],
			},
		],
		organizationMembers: new Map([[ORG, ["prn-me", "prn-agent"]]]),
		viewer: "prn-me",
		directory: new Map([
			["prn-me", { id: "prn-me", kind: "person", name: "You", handle: "you" }],
			[
				"prn-agent",
				{
					id: "prn-agent",
					kind: "agent",
					owner: "prn-me",
					name: agent.name,
					handle: agent.name,
					agentId: agent.id,
				},
			],
		]),
		conversations: new Map([
			[
				ORG,
				[
					{
						key: CONV_KEY,
						conversation: {
							id: CONV_ID,
							kind: "dm",
							visibility: "private",
							name: agent.name,
							lastSeq: 2,
						},
						granted: ["conversation.read", "message.post"],
						unread: 0,
						mentions: 0,
						lastReadSeq: 2,
					},
				],
			],
		]),
		messages: new Map([[CONV_KEY, messages]]),
		members: new Map([[CONV_KEY, ["prn-me", "prn-agent"]]]),
		milestones: new Map(),
		unsent: new Map(),
		refused: new Map(),
	};
	const ok = async () => ({ taken: true as const });
	const actions: TeamChannelsActions = {
		show: vi.fn(),
		showMoreMembers: vi.fn(ok),
		showEarlier: vi.fn(async () => ({ taken: true as const, came: false })),
		markRead: vi.fn(ok),
		post: vi.fn(ok),
		edit: vi.fn(ok),
		remove: vi.fn(ok),
		takeDown: vi.fn(ok),
		react: vi.fn(ok),
		answer: vi.fn(ok),
		readAttachment: (conversation, attachment, seq) =>
			mocks.readAttachment(conversation, attachment, seq),
		readAttachmentHead: (conversation, attachment, seq, limit) =>
			mocks.readAttachmentHead(conversation, attachment, seq, limit),
		openAttachment: () => mocks.openAttachment(),
		createChannel: vi.fn(async () => ({
			taken: true as const,
			conversation: CONV_KEY,
		})),
		openDirectMessage: vi.fn(async () => ({
			taken: true as const,
			conversation: CONV_KEY,
		})),
		tryAgain: vi.fn(ok),
		tryAllAgain: vi.fn(ok),
		closeRefused: vi.fn(),
		resetMemory: vi.fn(ok),
		signAgain: vi.fn(async () => ({ taken: true as const, signed: 0 })),
		writeAnyway: vi.fn(),
	};
	return { snapshot, actions };
}

function preview({ actions, snapshot }: TeamChannelsSource, attachment: TeamAttachment) {
	return (
		<TooltipProvider>
			<TeamChannelsProvider source={{ actions, snapshot: { ...snapshot } }}>
				<WorkSideFiles conversation={CONV_KEY} previewFile={{ conversation: CONV_KEY, attachment, seq: 2 }} />
			</TeamChannelsProvider>
		</TooltipProvider>
	);
}

const row: WorkRow = {
	key: `local\n${agent.id}`,
	waits: false,
	agent: {
		id: agent.id,
		profile: "local",
		managed: false,
		leads: false,
		needsPerson: false,
		session: "live",
		app: agent,
	},
	direct: {
		key: `local\n${CONV_ID}`,
		conversation: CONV_ID,
		kind: "dm",
		with: [
			{
				principal: "prn-agent",
				kind: "agent",
				agentId: agent.id,
				name: agent.name,
			},
		],
		newest: {
			seq: 2,
			atMs: Date.now() - 10_000,
			author: "prn-agent",
			text: "Drafted notes",
			files: 1,
		},
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

function defaultReadHead(
	_conversation: unknown,
	attachment: TeamAttachment,
): Promise<{ bytes: Uint8Array; whole: boolean }> {
	if (attachment.id === notesFile.id) {
		return Promise.resolve({ bytes: encode(NOTES_TEXT), whole: true });
	}
	if (attachment.id === traceFile.id) {
		return Promise.resolve({ bytes: encode(LOG_TEXT), whole: true });
	}
	if (attachment.id === codeFile.id) {
		return Promise.resolve({ bytes: encode(CODE_TEXT), whole: true });
	}
	if (attachment.id === htmlFile.id) {
		return Promise.resolve({ bytes: encode(HTML_TEXT), whole: true });
	}
	return Promise.reject(new Error("unknown_file"));
}

function defaultReadAttachment(
	_conversation: unknown,
	attachment: TeamAttachment,
): Promise<{ mime: string; dataB64: string }> {
	if (attachment.id === imageFile.id) {
		return Promise.resolve({
			mime: "image/png",
			dataB64: bytesToBase64(VALID_PNG_BYTES),
		});
	}
	return Promise.resolve({
		mime: attachment.mediaType,
		dataB64: bytesToBase64(encode(NOTES_TEXT)),
	});
}

describe("WorkSideFiles", () => {
	beforeEach(() => {
		vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
		vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
		mocks.openExternalUrl.mockReset();
		mocks.readAttachment.mockReset().mockImplementation(defaultReadAttachment);
		mocks.readAttachmentHead.mockReset().mockImplementation(defaultReadHead);
		mocks.openAttachment.mockReset().mockResolvedValue(undefined);
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useWorkSideStore.getState().openTab(row.key, "files");
		useChannelsView.setState({ messageJump: null });
		useStore.setState({ projects: [project], agents: [agent] });
		vi.stubGlobal(
			"IntersectionObserver",
			class {
				private readonly callback: IntersectionObserverCallback;
				constructor(callback: IntersectionObserverCallback) {
					this.callback = callback;
				}
				observe(target: Element) {
					this.callback(
						[
							{
								target,
								isIntersecting: true,
							} as IntersectionObserverEntry,
						],
						this as unknown as IntersectionObserver,
					);
				}
				disconnect() {}
				unobserve() {}
			},
		);
	});

	afterEach(() => {
		vi.unstubAllGlobals();
		cleanup();
		vi.restoreAllMocks();
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useChannelsView.setState({ messageJump: null });
	});

	it("lists agent files newest first with PR/issue links, renders Markdown in the side preview, and jumps to the message", async () => {
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource()}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		const fileButtons = within(aside).getAllByRole("button");
		const names = fileButtons.map((button) => button.textContent ?? "");
		const notesIdx = names.findIndex((text) => text.includes("release-notes.md"));
		const traceIdx = names.findIndex((text) => text.includes("auth-trace.log"));
		expect(notesIdx).toBeGreaterThanOrEqual(0);
		expect(traceIdx).toBeGreaterThan(notesIdx);

		// PR and issue links appear under Links and open externally.
		const prLink = within(aside).getByRole("button", {
			name: /PR #418/,
		});
		fireEvent.click(prLink);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"https://github.com/hebbianai/dure/pull/418",
		);

		// Clicking a Markdown file renders it via the shared viewer content (not raw # / pre-wrap),
		// keeping raw HTML inert as text.
		fireEvent.click(
			within(aside).getByRole("button", { name: /release-notes\.md/ }),
		);
		expect(
			await within(aside).findByRole("heading", { name: "Release 0.2.154" }),
		).toBeTruthy();
		expect(aside.querySelector("strong")?.textContent).toBe("Ship");
		expect(aside.querySelector("script")).toBeNull();
		expect(aside.textContent).toContain("<script>alert(1)</script>");
		expect(screen.queryByRole("dialog")).toBeNull();

		// "Go to message" dispatches the shared jump request for seq 2.
		const jumps: { conversation: string; seq: number }[] = [];
		const unsubscribe = useChannelsView.subscribe((state) => {
			if (state.messageJump) {
				jumps.push({
					conversation: String(state.messageJump.conversation),
					seq: state.messageJump.seq,
				});
			}
		});
		fireEvent.click(
			within(aside).getByRole("button", {
				name: t("work.side.files.goToMessage"),
			}),
		);
		unsubscribe();
		expect(jumps).toContainEqual({
			conversation: String(CONV_KEY),
			seq: 2,
		});
		await waitFor(() => {
			expect(useChannelsView.getState().messageJump).toBeNull();
		});

		// "Open" calls the channel's native openAttachment action.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.files.open") }),
		);
		expect(mocks.openAttachment).toHaveBeenCalledTimes(1);

		// Back returns to the Files list.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.tab.files") }),
		);
		expect(within(aside).getByText("auth-trace.log")).toBeTruthy();
	});

	it("renders code and logs unwrapped in the side preview and shows the 64 KB cut notice when truncated", async () => {
		mocks.readAttachmentHead.mockImplementation(
			(_conversation, attachment) => {
				if (attachment.id === traceFile.id) {
					return Promise.resolve({ bytes: encode(LOG_TEXT), whole: false });
				}
				return defaultReadHead(_conversation, attachment);
			},
		);

		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource([codeFile])}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});

		// Code uses LazyCodeEditor readOnly without line wrapping.
		fireEvent.click(within(aside).getByRole("button", { name: /tokens\.ts/ }));
		const editor = await within(aside).findByTestId("code-editor");
		expect(editor.dataset.file).toBe("tokens.ts");
		expect(editor.dataset.readonly).toBe("true");
		expect(editor.dataset.wordwrap).toBe("false");
		expect(editor.textContent).toContain("clearRefreshToken");

		// Back, then open log file: unwrapped monospace lines + truncation notice.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.tab.files") }),
		);
		fireEvent.click(
			within(aside).getByRole("button", { name: /auth-trace\.log/ }),
		);
		const pre = await waitFor(() => {
			const node = aside.querySelector('[data-slot="text-viewer"] pre');
			expect(node).toBeTruthy();
			return node as HTMLElement;
		});
		expect(pre.className).toContain("whitespace-pre");
		expect(pre.className).not.toContain("whitespace-pre-wrap");
		expect(
			within(aside).getByText(
				t("files.message.cut", { size: formatBytes(TEXT_PREVIEW_BYTES) }),
			),
		).toBeTruthy();
	});

	const clip = { ...imageFile, name: "demo.MP4", mediaType: "application/octet-stream", id: "file-video", bytes: 1700000 };

	it("keeps the selected MP4 player through activity, without reading the whole attachment", async () => {
		const release = vi.fn();
		const streamVideo = vi.fn(async () => ({ src: "dure-media://localhost/test", release }));
		const source = buildSource([clip]);
		source.actions.streamVideo = streamVideo;
		const view = render(preview(source, clip));
		const video = await screen.findByLabelText<HTMLVideoElement>(clip.name);
		expect(video.controls).toBe(true);
		expect(video.autoplay).toBe(false);
		Object.defineProperty(video, "duration", { value: 8 });
		fireEvent.loadedMetadata(video);
		expect(video.currentTime).toBe(0.001);
		expect(video.paused).toBe(true);
		expect(video.muted).toBe(false);
		video.currentTime = 5;
		fireEvent.loadedMetadata(video);
		expect(video.currentTime).toBe(5);
		video.muted = true;
		fireEvent.play(video);
		expect(video.muted).toBe(true);
		expect(video.getAttribute("src")).toBe("dure-media://localhost/test");
		expect(streamVideo).toHaveBeenCalledWith(CONV_KEY, clip, 2);
		view.rerender(preview(source, clip));
		expect(screen.getByLabelText(clip.name)).toBe(video);
		expect(streamVideo).toHaveBeenCalledTimes(1);
		expect(mocks.readAttachment).not.toHaveBeenCalled();
		expect(release).not.toHaveBeenCalled();
		view.rerender(preview(source, imageFile));
		expect(video.isConnected).toBe(false);
		expect(release).toHaveBeenCalledTimes(1);
		await screen.findByRole("img", { name: imageFile.name });
	});

	it("releases an unsupported video and keeps Open and Go to message", async () => {
		const release = vi.fn();
		const source = buildSource([clip]);
		source.actions.streamVideo = async () => ({ src: "dure-media://localhost/test", release });
		const open = vi.spyOn(source.actions, "openAttachment");
		render(preview(source, clip));
		const video = await screen.findByLabelText(clip.name);
		fireEvent.play(video);
		fireEvent.error(video);
		expect(screen.getByText(t("work.side.files.cannotPlay"))).toBeTruthy();
		expect(screen.queryByLabelText(clip.name)).toBeNull();
		expect(release).toHaveBeenCalledTimes(1);
		expect(screen.getByRole("button", { name: t("work.side.files.goToMessage") })).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("work.side.files.openWindow") }));
		expect(mocks.openAttachment).toHaveBeenCalledTimes(1);
		await waitFor(() => expect(screen.getByRole("button", { name: t("panels.fileViewer.openInDefaultApp") }).hasAttribute("disabled")).toBe(false));
		fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.openInDefaultApp") }));
		expect(open).toHaveBeenLastCalledWith(CONV_KEY, clip, 2, "default");
	});

	it("shows ordinary file details without a playback warning when the header is not MP4", async () => {
		const source = buildSource([clip]);
		source.actions.streamVideo = async () => { throw new Error("not a video"); };
		render(preview(source, clip));
		await waitFor(() => expect(screen.getAllByText(clip.name)).toHaveLength(2));
		expect(screen.queryByText(t("work.side.files.cannotPlay"))).toBeNull();
		expect(mocks.openAttachment).not.toHaveBeenCalled();
	});

	it("releases a late stream after the tab is closed and never reads a video in the list", async () => {
		const source = buildSource([clip]);
		const release = vi.fn();
		let finish!: () => void;
		const streamVideo = vi.fn(() => new Promise<{ src: string; release: () => void }>((resolve) => {
			finish = () => resolve({ src: "dure-media://localhost/test", release });
		}));
		source.actions.streamVideo = streamVideo;
		const view = render(
			<TeamChannelsProvider source={source}><WorkSideFiles conversation={CONV_KEY} /></TeamChannelsProvider>,
		);
		expect(streamVideo).not.toHaveBeenCalled();
		view.rerender(preview(source, clip));
		expect(streamVideo).toHaveBeenCalledTimes(1);
		view.unmount();
		await act(async () => finish());
		expect(release).toHaveBeenCalledTimes(1);
	});

	it("keeps one image read and its zoom through activity, but reads again on a new source", async () => {
		const source = buildSource([imageFile]);
		const view = render(preview(source, imageFile));
		// Another snapshot can arrive before the first read resolves.
		view.rerender(preview(source, imageFile));
		const image = await screen.findByRole("img", { name: imageFile.name });
		Object.defineProperties(image, {
			naturalWidth: { value: 1200 },
			naturalHeight: { value: 800 },
			clientWidth: { value: 400 },
		});
		fireEvent.load(image);
		fireEvent.doubleClick(image);
		expect(image.style.width).toBe("1200px");
		for (let i = 0; i < 10; i++) view.rerender(preview(source, imageFile));
		expect(mocks.readAttachment).toHaveBeenCalledTimes(1);
		expect(screen.getByRole("img", { name: imageFile.name })).toBe(image);
		expect(image.style.width).toBe("1200px");

		view.rerender(preview(buildSource([imageFile]), imageFile));
		expect(await screen.findByRole("img", { name: imageFile.name })).not.toBe(image);
		expect(mocks.readAttachment).toHaveBeenCalledTimes(2);
	});

	it("ignores a late image read after switching to a text file", async () => {
		const source = buildSource([imageFile]);
		let finish!: () => void;
		mocks.readAttachment.mockImplementationOnce(() => new Promise((resolve) => {
			finish = () => resolve({ mime: imageFile.mediaType, dataB64: bytesToBase64(VALID_PNG_BYTES) });
		}));
		const view = render(preview(source, imageFile));
		view.rerender(preview(source, notesFile));
		const heading = await screen.findByText("Ship");
		await act(async () => finish());
		view.rerender(preview(source, notesFile));
		expect(screen.getByText("Ship")).toBe(heading);
		expect(mocks.readAttachmentHead).toHaveBeenCalledTimes(1);
	});

	it("validates image bytes via inlineImage and renders ImageViewerBody, rejecting invalid bytes", async () => {
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource([imageFile])}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(
			within(aside).getByRole("button", { name: /capture\.png/ }),
		);
		const img = await within(aside).findByRole("img", { name: "capture.png" });
		expect(img.getAttribute("src")).toMatch(/^data:image\/png;base64,/);

		// Invalid image bytes fail closed with previewFailed.
		mocks.readAttachment.mockResolvedValueOnce({
			mime: "image/png",
			dataB64: btoa("not-a-png"),
		});
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.tab.files") }),
		);
		fireEvent.click(
			within(aside).getByRole("button", { name: /capture\.png/ }),
		);
		expect(
			await within(aside).findByText(t("work.side.files.previewFailed")),
		).toBeTruthy();

		// Clicking the image thumbnail in the message opens the side preview, never a dialog.
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		const openThumb = await screen.findByRole("button", {
			name: t("agents.chat.image.open", { name: "capture.png" }),
		});
		fireEvent.click(openThumb);
		const reopened = await screen.findByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(
			await within(reopened).findByRole("img", { name: "capture.png" }),
		).toBeTruthy();
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("opens a file in the side preview (never a modal dialog) from the message card title and Show more", async () => {
		// Start with the right side closed.
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource()}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		// Wait for both text attachment cards to load in the message timeline.
		const moreButtons = await screen.findAllByRole("button", {
			name: t("team.attachment.showMore"),
		});
		expect(moreButtons.length).toBeGreaterThanOrEqual(2);

		// Clicking "Show more" on the Markdown card opens the side preview, not a dialog.
		const cards = Array.from(
			document.querySelectorAll('[data-slot="text-attachment"]'),
		) as HTMLElement[];
		const notesCard = cards.find((card) =>
			card.textContent?.includes("release-notes.md"),
		) as HTMLElement;
		const logCard = cards.find((card) =>
			card.textContent?.includes("auth-trace.log"),
		) as HTMLElement;
		expect(notesCard).toBeTruthy();
		expect(logCard).toBeTruthy();

		fireEvent.click(
			within(notesCard).getByRole("button", {
				name: t("team.attachment.showMore"),
			}),
		);
		const aside = await screen.findByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(
			await within(aside).findByRole("heading", { name: "Release 0.2.154" }),
		).toBeTruthy();
		expect(screen.queryByRole("dialog")).toBeNull();

		// Clicking the message card's file name opens that file in the same side preview.
		const logNameButton = logCard.querySelector(
			'[data-slot="text-attachment-name"]',
		) as HTMLButtonElement;
		fireEvent.click(logNameButton);
		await waitFor(() => {
			expect(
				aside.querySelector('[data-slot="work-side-file-preview"]')?.textContent,
			).toContain("auth-trace.log");
		});
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("renders an HTML attachment inline as a sandboxed card and previews it rendered in the side pane", async () => {
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource([htmlFile])}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		const inlinePreview = await screen.findByRole("button", {
			name: t("agents.chat.image.open", { name: "summary-report.html" }),
		});
		const inlineFrame = inlinePreview.querySelector("iframe") as HTMLIFrameElement;
		expect(inlineFrame.getAttribute("sandbox")).toBe("");
		expect(inlineFrame.getAttribute("srcdoc")).toContain("Build Summary");
		expect(inlinePreview.closest('[data-slot="text-attachment"]')?.querySelector("pre")).toBeNull();

		// Clicking the inline HTML card opens a flush sandboxed HTML preview in the right side pane.
		fireEvent.click(inlinePreview);
		const aside = await screen.findByRole("complementary", {
			name: t("work.side.label"),
		});
		const htmlViewer = await waitFor(() => {
			const node = aside.querySelector('[data-slot="html-viewer"]');
			expect(node).toBeTruthy();
			return node as HTMLElement;
		});
		expect(within(htmlViewer).getByText(t("panels.fileViewer.htmlScriptsBlocked"))).toBeTruthy();
		const viewerFrame = htmlViewer.querySelector("iframe") as HTMLIFrameElement;
		expect(viewerFrame.getAttribute("sandbox")).toBe("");
		expect(viewerFrame.getAttribute("srcdoc")).toContain("Content-Security-Policy");
		expect(viewerFrame.getAttribute("srcdoc")).not.toContain("<script>");
		expect(aside.querySelector('[data-testid="code-editor"]')).toBeNull();
		expect(screen.queryByRole("dialog")).toBeNull();

		// Truncated HTML loads full bytes in the side preview via readAttachment.
		const largeHtml: TeamAttachment = {
			...htmlFile,
			id: "file-html-large",
			name: "full-report.html",
			bytes: 120_000,
		};
		mocks.readAttachmentHead.mockImplementation((_conversation, attachment) => {
			if (attachment.id === largeHtml.id) {
				return Promise.resolve({ bytes: encode("<!doctype html><html><body><h1>Head</h1>"), whole: false });
			}
			return defaultReadHead(_conversation, attachment);
		});
		mocks.readAttachment.mockImplementation((_conversation, attachment) => {
			if (attachment.id === largeHtml.id) {
				return Promise.resolve({
					mime: "text/plain",
					dataB64: bytesToBase64(encode(HTML_FULL_TEXT)),
				});
			}
			return defaultReadAttachment(_conversation, attachment);
		});

		cleanup();
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useWorkSideStore.getState().openTab(row.key, "files");
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource([largeHtml])}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);
		const reopened = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(within(reopened).getByRole("button", { name: /full-report\.html/ }));
		await waitFor(() => {
			const frame = reopened.querySelector('[data-slot="html-viewer"] iframe') as HTMLIFrameElement | null;
			expect(frame?.getAttribute("srcdoc")).toContain("Full report footer.");
		});
		expect(reopened.querySelector('[data-slot="text-viewer-cut"]')).toBeNull();
	});
});

it("says that it reads files its messages would bring while this computer's backend starts (#4418)", () => {
	const files = render(<WorkSideFiles starting />);
	expect(files.container.textContent).toBe(t("work.conversation.reading"));
	files.rerender(<WorkSideFiles />);
	expect(files.container.textContent).toBe(t("work.side.files.empty"));
});
