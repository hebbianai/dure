// @vitest-environment jsdom

import { readFileSync } from "node:fs";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { ChatAttachmentTargetContext } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import { formatWorkedDuration, opaqueJsonText } from "@/lib/agents/chat/chatFormat";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import queuedAgainVectors from "../../../../crates/dure-app/testdata/input-shown-once-v1.json";
import workMessages from "../../../../crates/dure-app/testdata/work-message-v1.json";

const mocks = vi.hoisted(() => ({
	renderMarkdown: vi.fn(),
	readChatAttachment: vi.fn(),
	readProviderTranscriptImages: vi.fn(),
}));

vi.mock("@/lib/agents/chat/chatFormat", { spy: true });

vi.mock("@/lib/ipc", () => ({
	readChatAttachment: (path: string) => mocks.readChatAttachment(path),
	readProviderTranscriptImages: (...read: unknown[]) =>
		mocks.readProviderTranscriptImages(...read),
}));

const unavailableLine = () =>
	document.querySelector('[data-slot="message-images-unavailable"]')
		?.textContent;

vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => {
		mocks.renderMarkdown(markdown);
		return <div>{markdown}</div>;
	},
}));

function page(): AgentTimelinePageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			agentId: "agent-1",
			providerId: "codex",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: {
				runtimeGeneration: "runtime-1",
				providerEpoch: "provider-1",
			},
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows: [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "historical-message",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-1",
					body: {
						type: "message",
						role: "assistant",
						markdown: "historical markdown",
					},
					createdAtMs: 1,
				},
			},
		],
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "timeline-1", sequence: 1 },
		hasMore: false,
	};
}

function pageWithDuplicateTurnStart(): AgentTimelinePageV1 {
	const value = page();
	value.rows = [
		{
			cursor: { epoch: "timeline-1", sequence: 1 },
			item: {
				itemId: "client-turn-start",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: null,
				body: { type: "lifecycle", state: "turn_started", detail: null },
				createdAtMs: 1,
			},
		},
		{
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "user-message",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: null,
				body: { type: "message", role: "user", markdown: "client prompt" },
				createdAtMs: 2,
			},
		},
		{
			cursor: { epoch: "timeline-1", sequence: 3 },
			item: {
				itemId: "provider-turn-start",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: "provider-start",
				body: { type: "lifecycle", state: "turn_started", detail: null },
				createdAtMs: 3,
			},
		},
		{
			cursor: { epoch: "timeline-1", sequence: 4 },
			item: {
				itemId: "assistant-message",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: "provider-message",
				body: {
					type: "message",
					role: "assistant",
					markdown: "provider answer",
				},
				createdAtMs: 4,
			},
		},
		{
			cursor: { epoch: "timeline-1", sequence: 5 },
			item: {
				itemId: "turn-complete",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: "provider-complete",
				body: { type: "lifecycle", state: "turn_completed", detail: null },
				createdAtMs: 5,
			},
		},
	];
	value.finalCursor = { epoch: "timeline-1", sequence: 5 };
	return value;
}

function pageWithBackfilledFailedTurn(): AgentTimelinePageV1 {
	const value = pageWithDuplicateTurnStart();
	value.rows[4] = {
		cursor: { epoch: "timeline-1", sequence: 5 },
		item: {
			itemId: "turn-failed",
			turnId: "shared-turn",
			clientMessageId: "shared-message",
			providerMessageId: null,
			body: {
				type: "lifecycle",
				state: "turn_failed",
				detail: "runtime_replaced",
			},
			createdAtMs: 5,
		},
	};
	value.rows.push(
		{
			cursor: { epoch: "timeline-1", sequence: 6 },
			item: {
				itemId: "backfilled-assistant-message",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: "provider-backfill",
				body: {
					type: "message",
					role: "assistant",
					markdown: "backfilled answer",
				},
				createdAtMs: 1,
			},
		},
		{
			cursor: { epoch: "timeline-1", sequence: 7 },
			item: {
				itemId: "backfilled-turn-canceled",
				turnId: "shared-turn",
				clientMessageId: "shared-message",
				providerMessageId: null,
				body: { type: "lifecycle", state: "turn_canceled", detail: null },
				createdAtMs: 1,
			},
		},
	);
	value.finalCursor = { epoch: "timeline-1", sequence: 7 };
	return value;
}

const attachmentObservers = new Map<Element, (visible: boolean) => void>();

function revealAttachments(count = attachmentObservers.size) {
	act(() => {
		for (const reveal of [...attachmentObservers.values()].slice(0, count)) {
			reveal(true);
		}
	});
}

function attachmentPage(paths: string[]) {
	const source = page();
	source.rows[0]!.item.body = {
		type: "message",
		role: "user",
		markdown: buildPromptWithAttachments("Images", paths),
	};
	return source;
}

describe("TranscriptContents", () => {
	beforeEach(() => {
		// jsdom has no layout; expose a visible viewport to the real virtualizer.
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		vi.stubGlobal(
			"IntersectionObserver",
			class {
				private targets = new Set<Element>();
				constructor(private callback: IntersectionObserverCallback) {}
				observe(target: Element) {
					this.targets.add(target);
					attachmentObservers.set(target, (isIntersecting) =>
						this.callback(
							[{ target, isIntersecting } as IntersectionObserverEntry],
							this as unknown as IntersectionObserver,
						),
					);
				}
				disconnect() {
					for (const target of this.targets) attachmentObservers.delete(target);
					this.targets.clear();
				}
			},
		);
	});

	afterEach(() => {
		cleanup();
		attachmentObservers.clear();
		vi.unstubAllGlobals();
		vi.restoreAllMocks();
		mocks.renderMarkdown.mockClear();
		vi.mocked(opaqueJsonText).mockClear();
	});

	it("serializes opaque plans only while expanded, including after appends and updates", async () => {
		const initial = page();
		const template = initial.rows[0]!;
		initial.rows = Array.from({ length: 16 }, (_, index) => ({
			cursor: { epoch: "timeline-1", sequence: index + 1 },
			item: {
				...template.item,
				itemId: `plan-${index}`,
				body: {
					type: "plan" as const,
					value: { opaqueDetails: "x".repeat(32_768) },
				},
			},
		}));
		initial.finalCursor = { epoch: "timeline-1", sequence: 16 };
		const transcript = (source: AgentTimelinePageV1) => (
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>
		);
		const view = render(transcript(initial));
		expect(opaqueJsonText).not.toHaveBeenCalled();
		expect(view.container.querySelector("pre")).toBeNull();

		const appended = {
			...initial,
			rows: [
				...initial.rows,
				{ ...template, cursor: { epoch: "timeline-1", sequence: 17 } },
			],
			finalCursor: { epoch: "timeline-1", sequence: 17 },
		};
		view.rerender(transcript(appended));
		expect(screen.getByText("historical markdown")).toBeTruthy();
		expect(opaqueJsonText).not.toHaveBeenCalled();

		const disclosure = view.container.querySelector("details")!;
		fireEvent.click(disclosure.querySelector("summary")!);
		await waitFor(() => expect(opaqueJsonText).toHaveBeenCalledTimes(1));
		expect(view.container.querySelectorAll("pre")).toHaveLength(1);
		expect(disclosure.textContent).toContain("x".repeat(32_768));

		const update = (opaqueDetails: string) => ({
			...appended,
			rows: appended.rows.map((row, index) =>
				index === 0
					? {
							...row,
							item: {
								...row.item,
								body: { type: "plan" as const, value: { opaqueDetails } },
							},
						}
					: row,
			),
		});
		view.rerender(transcript(update("Updated while open")));
		expect(disclosure.textContent).toContain("Updated while open");
		expect(opaqueJsonText).toHaveBeenCalledTimes(2);

		fireEvent.click(disclosure.querySelector("summary")!);
		await waitFor(() => expect(view.container.querySelector("pre")).toBeNull());
		view.rerender(transcript(update("Latest closed snapshot")));
		expect(opaqueJsonText).toHaveBeenCalledTimes(2);
		fireEvent.click(disclosure.querySelector("summary")!);
		await waitFor(() =>
			expect(disclosure.textContent).toContain("Latest closed snapshot"),
		);
		expect(opaqueJsonText).toHaveBeenCalledTimes(3);
	});

	it("reads only the four nearby attachments among twenty mounted images", async () => {
		mocks.readChatAttachment
			.mockReset()
			.mockResolvedValue({ mime: "image/png", dataB64: "aGk=" });
		const paths = Array.from(
			{ length: 20 },
			(_, index) => `/home/x/.dure/chat-attachments/session-1/${index}.png`,
		);
		const view = render(
			<TranscriptContents
				page={attachmentPage(paths)}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(mocks.readChatAttachment).not.toHaveBeenCalled();
		revealAttachments(4);
		expect(mocks.readChatAttachment).toHaveBeenCalledTimes(4);
		await view.findByAltText("3.png");
		expect(view.queryByAltText("4.png")).toBeNull();
		expect(view.getByLabelText("4.png").getAttribute("aria-busy")).toBe("true");
		expect(mocks.readChatAttachment.mock.calls.map(([path]) => path)).toEqual(
			paths.slice(0, 4),
		);
		revealAttachments(1);
		await view.findByAltText("4.png");
		expect(mocks.readChatAttachment).toHaveBeenCalledTimes(5);
	});

	it("ignores non-intersections and duplicate notifications after a failed read", async () => {
		mocks.readChatAttachment.mockReset().mockRejectedValue(new Error("gone"));
		const view = render(
			<TranscriptContents
				page={attachmentPage([
					"/home/x/.dure/chat-attachments/session-1/missing.png",
				])}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const [notify] = attachmentObservers.values();
		expect(notify).toBeTypeOf("function");
		act(() => notify!(false));
		expect(mocks.readChatAttachment).not.toHaveBeenCalled();
		await act(async () => notify!(true));
		act(() => {
			notify!(false);
			notify!(true);
		});
		expect(mocks.readChatAttachment).toHaveBeenCalledTimes(1);
		expect(unavailableLine()).toBe(t("agents.chat.image.unavailable"));
		expect(view.queryByAltText("missing.png")).toBeNull();
		expect(attachmentObservers.size).toBe(0);
	});

	it("says images a message sent to a Host went there, with the file icon, and never reads them here", () => {
		mocks.readChatAttachment.mockReset();
		render(
			<ChatAttachmentTargetContext.Provider
				value={{ kind: "host", hostId: "host-1", hostName: "Build box" }}
			>
				<TranscriptContents
					page={attachmentPage([
						"/tmp/dure-drop.a1/before.png",
						"/tmp/dure-drop.a1/after.png",
					])}
					loadingOlder={false}
					onLoadOlder={async () => {}}
				/>
			</ChatAttachmentTargetContext.Provider>,
		);
		const line = document.querySelector('[data-slot="message-images-on-host"]');
		expect(line?.textContent).toBe(
			t("agents.chat.image.sentToHostCount", { count: 2, host: "Build box" }),
		);
		expect(line?.querySelector("svg")?.getAttribute("class")).toContain("lucide-file");
		expect(unavailableLine()).toBeUndefined();
		expect(attachmentObservers.size).toBe(0);
		expect(mocks.readChatAttachment).not.toHaveBeenCalled();
	});

	it("does not read an attachment after its row unmounts before intersection", () => {
		mocks.readChatAttachment.mockReset();
		const view = render(
			<TranscriptContents
				page={attachmentPage([
					"/home/x/.dure/chat-attachments/session-1/hidden.png",
				])}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const [notify] = attachmentObservers.values();
		expect(notify).toBeTypeOf("function");
		view.unmount();
		act(() => notify!(true));
		expect(mocks.readChatAttachment).not.toHaveBeenCalled();
		expect(attachmentObservers.size).toBe(0);
	});

	it("discards a late attachment read after the message replaces its path", async () => {
		let finish!: (value: { mime: string; dataB64: string }) => void;
		mocks.readChatAttachment
			.mockReset()
			.mockResolvedValue({ mime: "image/png", dataB64: "bmV3" })
			.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						finish = resolve;
					}),
			);
		const view = render(
			<TranscriptContents
				page={attachmentPage([
					"/home/x/.dure/chat-attachments/session-1/old.png",
				])}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		revealAttachments();
		view.rerender(
			<TranscriptContents
				page={attachmentPage([
					"/home/x/.dure/chat-attachments/session-1/new.png",
				])}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(view.queryByAltText("old.png")).toBeNull();
		expect(view.getByLabelText("new.png")).toBeTruthy();
		revealAttachments();
		const image = await view.findByAltText("new.png");
		await act(async () => finish({ mime: "image/png", dataB64: "b2xk" }));
		expect(image.getAttribute("src")).toBe("data:image/png;base64,bmV3");
		expect(view.queryByAltText("old.png")).toBeNull();
		expect(mocks.readChatAttachment).toHaveBeenCalledTimes(2);
	});

	it.each([20, 120, 127, 128, 1_000])(
		"mounts and parses only a viewport window of %i retained answers",
		(count) => {
			const height = vi
				.spyOn(HTMLElement.prototype, "offsetHeight", "get")
				.mockReturnValue(600);
			try {
				const source = page();
				const template = source.rows[0]!;
				source.rows = Array.from({ length: count }, (_, index) => ({
					cursor: { epoch: "timeline-1", sequence: index + 1 },
					item: {
						...template.item,
						itemId: `item-${index}`,
						turnId: "long-turn",
						clientMessageId: "long-message",
						body: {
							type: "message" as const,
							role: "assistant" as const,
							markdown: `Answer ${index}\n\n${"- List item with **detail**\n".repeat(20)}`,
						},
					},
				}));
				const view = render(
					<TranscriptContents
						page={source}
						loadingOlder={false}
						onLoadOlder={async () => {}}
					/>,
				);
				const mounted = view.container.querySelectorAll(
					"[data-agent-chat-row-anchors]",
				).length;
				expect(mounted).toBeGreaterThan(0);
				expect(mounted).toBeLessThan(Math.min(count, 32));
				expect(mocks.renderMarkdown.mock.calls.length).toBeGreaterThan(0);
				expect(mocks.renderMarkdown.mock.calls.length).toBeLessThan(
					Math.min(count, 40),
				);
				expect(source.rows).toHaveLength(count);
			} finally {
				cleanup();
				height.mockRestore();
			}
		},
	);

	it("does not rerender retained history for a live-text-only update", () => {
		const initial = page();
		const view = render(
			<TranscriptContents
				page={initial}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);

		view.rerender(
			<TranscriptContents
				page={{
					...initial,
					liveText: [
						{
							streamId: "live-1",
							itemId: "live-item-1",
							kind: "assistant",
							text: "live markdown",
							turnId: null,
							clientMessageId: null,
							providerMessageId: "provider-message-live",
							updatedAtMs: 2,
						},
					],
				}}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);

		expect(
			mocks.renderMarkdown.mock.calls.filter(
				([markdown]) => markdown === "historical markdown",
			),
		).toHaveLength(1);
		expect(mocks.renderMarkdown).toHaveBeenCalledWith("live markdown");
	});

	it("offers an action when earlier canonical history is available", () => {
		const initial = page();
		initial.hasMore = true;
		const loadOlder = vi.fn(async () => {});
		render(
			<TranscriptContents
				page={initial}
				loadingOlder={false}
				onLoadOlder={loadOlder}
			/>,
		);

		const action = screen.getByRole("button", {
			name: t("agents.chat.loadEarlierHistory"),
		});
		action.click();
		expect(loadOlder).toHaveBeenCalledTimes(1);
	});

	it("renders duplicate client and provider turn-start evidence with one key", () => {
		const consoleError = vi
			.spyOn(console, "error")
			.mockImplementation(() => {});
		try {
			const view = render(
				<TranscriptContents
					page={pageWithDuplicateTurnStart()}
					loadingOlder={false}
					onLoadOlder={async () => {}}
				/>,
			);

			expect(view.getByText("client prompt")).toBeTruthy();
			expect(view.getByText("provider answer")).toBeTruthy();
			expect(
				view.container.querySelectorAll('[class~="group/turn"]'),
			).toHaveLength(1);
			expect(
				consoleError.mock.calls.filter(
					([message]) =>
						typeof message === "string" && message.includes("same key"),
				),
			).toEqual([]);
		} finally {
			consoleError.mockRestore();
		}
	});

	it("gives a backfilled span of the same failed turn a unique render key", () => {
		const consoleError = vi
			.spyOn(console, "error")
			.mockImplementation(() => {});
		try {
			const source = pageWithBackfilledFailedTurn();
			expect(
				projectAgentChatTranscript(source.rows).flatMap((block) =>
					block.kind === "turn" ? [block.key] : [],
				),
			).toEqual(["timeline-1:1", "timeline-1:6"]);
			const view = render(
				<TranscriptContents
					page={source}
					loadingOlder={false}
					onLoadOlder={async () => {}}
				/>,
			);

			expect(view.getByText("provider answer")).toBeTruthy();
			expect(view.getByText("backfilled answer")).toBeTruthy();
			expect(
				view.container.querySelectorAll('[class~="group/turn"]'),
			).toHaveLength(2);
			expect(
				consoleError.mock.calls.filter(
					([message]) =>
						typeof message === "string" && message.includes("same key"),
				),
			).toEqual([]);
		} finally {
			consoleError.mockRestore();
		}
	});

	it("overlays a finished turn's copy action on the turn separation, taking no row", () => {
		const view = render(
			<TranscriptContents
				page={pageWithDuplicateTurnStart()}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);

		const footers = view.container.querySelectorAll<HTMLElement>(
			"[data-agent-turn-footer]",
		);
		expect(footers).toHaveLength(1);
		const footer = footers[0]!;
		// The turn's last row carries the footer and ends with the separation;
		// alone with its copy action, the footer sits inside that separation.
		const closing = footer.closest<HTMLElement>('[class~="group/turn"]');
		expect(closing?.textContent).toContain("provider answer");
		expect(closing?.classList).toContain("pb-chat-turn");
		expect(footer.classList).toContain("absolute");
		expect(footer.classList).toContain("h-chat-turn");
		// Hidden until hover, the action still takes keyboard focus.
		const copy = screen.getByRole("button", {
			name: t("agents.chat.copyResponse"),
		});
		expect(footer.contains(copy)).toBe(true);
		expect(copy.classList).toContain("focus-visible:opacity-100");
		copy.focus();
		expect(document.activeElement).toBe(copy);
		// The prompt sits a row above the answer, inside the same turn.
		const prompt = view.getByText("client prompt").closest("[data-index] > *");
		expect(prompt?.classList).toContain("pb-2");
	});

	it("gives a turn's outcome its own row below the turn, the copy action after its words", () => {
		const view = render(
			<TranscriptContents
				page={pageWithBackfilledFailedTurn()}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);

		const footers = Array.from(
			view.container.querySelectorAll<HTMLElement>("[data-agent-turn-footer]"),
		);
		expect(footers.map((footer) => footer.textContent)).toEqual([
			t("agents.chat.turnFailure.runtimeReplaced"),
			t("agents.chat.lifecycle.turn_canceled"),
		]);
		for (const footer of footers) {
			expect(footer.classList).not.toContain("absolute");
			// The words lead, aligned with the turn's text; the action follows.
			expect(footer.firstElementChild?.tagName).toBe("SPAN");
			expect(footer.lastElementChild?.getAttribute("aria-label")).toBe(
				t("agents.chat.copyResponse"),
			);
		}
	});

	it.each([
		["cloud_cli_missing", "provider_error", "work.cloud.install"],
		["cloud_cli_old", "provider_error", "work.cloud.update"],
		["cloud_sign_in", "authentication_failed", "work.cloud.signIn"],
		["cloud_environment_unavailable", "provider_error", "work.cloud.publish"],
		["cloud_turn_failed", "provider_error", "agents.chat.cloudContactLost.check"],
		["cloud_not_resumable", "provider_error", "work.cloud.notResumable"],
		["cloud_future", "provider_error", null],
		["provider_assistant_error", "provider_error", null],
		["cloud_usage_limit", "usage_limit", null],
		["cloud_rate_limit", "rate_limit", null],
	] as const)("shows %s once in the failed turn, in the app's language when known", async (code, reason, key) => {
		const language = currentLang();
		await ensureLangLoaded("ko");
		setLang("ko");
		try {
			const message = "Check the environment ID and publish the environment in Codex.";
			const value = pageWithDuplicateTurnStart();
			value.rows[3]!.item.body = { type: "error", code, message };
			value.rows[4]!.item.body = { type: "lifecycle", state: "turn_failed", detail: reason };
			const view = render(
				<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
			);
			const footer = view.container.querySelector("[data-agent-turn-footer]");
			const limit = reason === "usage_limit" || reason === "rate_limit";
			const detail = key ? t(key, { name: "Codex Cloud", provider: "Codex", version: "0.179.0" }) : message;
			if (key) expect(detail).toMatch(/[가-힣]/);
			expect(footer?.querySelector("[data-selectable]")?.textContent).toBe(limit ? undefined : detail);
			expect(view.queryAllByText(message)).toHaveLength(key || limit ? 0 : 1);
		} finally {
			setLang(language);
		}
	});

	it("translates a cloud error even when its failure is off the page", () => {
		const value = page();
		value.rows[0]!.item.body = { type: "error", code: "cloud_sign_in", message: "Fallback" };
		const view = render(
			<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
		);
		expect(view.getByText(t("work.cloud.signIn", { name: "Codex Cloud", provider: "Codex" }))).toBeDefined();
	});

	it("leads a failed turn with Dure's sentence and the provider's own words muted beneath it", () => {
		const words =
			"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
		const value = pageWithDuplicateTurnStart();
		const failedTurnRow = (
			sequence: number,
			itemId: string,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: null,
				clientMessageId: "shared-message",
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		value.rows.splice(
			3,
			2,
			failedTurnRow(4, "failure-cause", {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "turn_failure_cause",
				value: { error: "unknown", status: 400 },
			}),
			failedTurnRow(5, "failure-words", {
				type: "error",
				code: "provider_assistant_error",
				message: words,
			}),
			failedTurnRow(6, "turn-failed", {
				type: "lifecycle",
				state: "turn_failed",
				detail: "provider_error",
			}),
		);
		value.finalCursor = { epoch: "timeline-1", sequence: 6 };
		value.latestFailure = { itemId: "turn-failed", createdAtMs: 6, reason: "provider_error", userInput: null };
		const transcript = () => (
			<TranscriptContents page={{ ...value }} loadingOlder={false} onLoadOlder={async () => {}} />
		);
		const view = render(transcript());

		const footer = view.container.querySelector<HTMLElement>("[data-agent-turn-footer]");
		const [sentence, detail] = Array.from(footer?.children ?? []);
		expect(sentence?.textContent).toBe(t("agents.chat.turnFailure.requestRejected"));
		expect(sentence?.classList).toContain("text-destructive");
		expect(detail?.textContent).toBe(words);
		expect(detail?.hasAttribute("data-selectable")).toBe(true);
		// The words are the failure's, not an alert of their own above it.
		expect(view.getAllByText(words)).toHaveLength(1);

		// A failure the conversation went on after is no error any more (#4529).
		value.latestFailure = null;
		view.rerender(transcript());
		expect(view.getByText(t("agents.chat.turnFailure.requestRejected")).classList).not.toContain(
			"text-destructive",
		);
	});

	it.each([
		["usage_limit", "agents.chat.turnFailure.usageLimit", "text-status-warn"],
		["provider_error", "agents.chat.turnFailure.providerError", "text-destructive"],
	] as const)("draws a page that begins at a %s in that failure's colour", (detail, copy, colour) => {
		const value = page();
		value.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 6 },
				item: {
					itemId: "turn-failed",
					turnId: null,
					clientMessageId: "m1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_failed", detail },
					createdAtMs: 6,
				},
			},
		];
		value.finalCursor = { epoch: "timeline-1", sequence: 6 };
		const view = render(
			<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
		);
		expect(view.getByText(t(copy)).classList).toContain(colour);
	});

	it("draws a message Dure queued again once, and the turn that was cut as one quiet line", () => {
		const question = "What is the capital of France?";
		const value = page();
		const at = (
			sequence: number,
			clientMessageId: string | null,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: null,
				clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		value.rows = [
			at(1, "m1", { type: "lifecycle", state: "turn_started", detail: null }),
			at(2, "m1", { type: "message", role: "user", markdown: question }),
			at(3, null, {
				type: "lifecycle",
				state: "session_exited",
				detail: '{"code":null,"signal":"SIGKILL"}',
			}),
			at(4, "m1", {
				type: "lifecycle",
				state: "turn_failed",
				detail: "runtime_replaced",
			}),
			at(5, "m1-queued", { type: "queued_input", state: "dispatched" }),
			at(6, "m1-queued", { type: "lifecycle", state: "turn_started", detail: null }),
			at(7, "m1-queued", { type: "message", role: "user", markdown: question }),
			at(8, null, { type: "message", role: "assistant", markdown: "Paris." }),
			at(9, "m1-queued", { type: "lifecycle", state: "turn_completed", detail: null }),
		];
		value.finalCursor = { epoch: "timeline-1", sequence: 9 };
		const view = render(
			<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
		);

		expect(view.getAllByText(question)).toHaveLength(1);
		expect(view.getByText(t("agents.chat.messageQueuedAgainOne"))).toBeTruthy();
		expect(view.container.querySelector(".text-destructive")).toBeNull();
		expect(view.queryByText(t("agents.chat.turnFailure.runtimeReplaced"))).toBeNull();
		expect(view.queryByText(t("agents.chat.lifecycle.turn_interrupted"))).toBeNull();
	});

	it("says in a message's place that its sender deleted it, with nothing under it (#5097)", () => {
		type Body = AgentTimelinePageV1["rows"][number]["item"]["body"];
		const at = (sequence: number, clientMessageId: string | null, body: Body) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: null,
				clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		// What the backend gives of a deleted message: its own row, the row
		// that said its delivery could not be confirmed, and the row that
		// tells of the delete.
		const deleted = (inPlace: boolean): Body => ({
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "deleted",
			value: inPlace ? { clientMessageId: "m2", message: true } : { clientMessageId: "m2" },
		});
		const value = page();
		value.rows = [
			at(1, "m1", { type: "lifecycle", state: "turn_started", detail: null }),
			at(2, "m1", { type: "message", role: "user", markdown: "Run the tests." }),
			at(3, "m2", deleted(true)),
			at(4, "m2", deleted(false)),
			at(5, null, { type: "message", role: "assistant", markdown: "They pass." }),
			at(6, "m1", { type: "lifecycle", state: "turn_completed", detail: null }),
			at(7, "m2", deleted(false)),
		];
		value.finalCursor = { epoch: "timeline-1", sequence: 7 };
		const view = render(
			<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
		);

		const lines = view.getAllByText(t("team.message.deleted"));
		expect(lines).toHaveLength(1);
		const [line] = lines;
		// Muted words on the person's side, in no bubble, and alone.
		expect(line?.className).toContain("text-muted-foreground");
		expect(line?.closest("article")).toBeNull();
		expect(line?.parentElement?.className).toContain("justify-end");
		expect(line?.parentElement?.childElementCount).toBe(1);
		expect(view.getByText("Run the tests.").closest("article")).not.toBeNull();
		expect(view.queryByText(t("agents.chat.empty"))).toBeNull();
	});

	it("says in one line that two messages of a cut turn were queued again", () => {
		const value = page();
		const vector = queuedAgainVectors.cases.find(
			(entry) => entry.case === "two messages of one cut turn were queued again",
		);
		value.rows = (vector?.rows ?? []) as AgentTimelinePageV1["rows"];
		value.finalCursor = { epoch: "timeline-1", sequence: value.rows.length };
		const view = render(
			<TranscriptContents page={value} loadingOlder={false} onLoadOlder={async () => {}} />,
		);

		expect(view.getAllByText("What is the capital of France?")).toHaveLength(1);
		expect(view.getAllByText("And of Italy?")).toHaveLength(1);
		expect(view.getByText(t("agents.chat.messageQueuedAgainMany"))).toBeTruthy();
		expect(view.queryByText(t("agents.chat.messageQueuedAgainOne"))).toBeNull();
	});

	it("shows no empty hint over a first message that waits", () => {
		const value = page();
		value.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "queued",
					turnId: null,
					clientMessageId: "m1",
					providerMessageId: null,
					body: { type: "queued_input", state: "queued" },
					createdAtMs: 1,
				},
			},
		];
		const waiting = (inputs: NonNullable<AgentTimelinePageV1["queuedInputs"]>["inputs"]) => (
			<TranscriptContents
				page={{
					...value,
					queuedInputs: {
						interactionSessionId: "interaction-1",
						inputs,
						nextAfter: null,
					},
				}}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>
		);
		const view = render(
			waiting([{ clientMessageId: "m1", sequence: 1, preview: "Hello" }]),
		);
		expect(view.queryByText(t("agents.chat.empty"))).toBeNull();

		// Taken back out of the queue, it leaves an empty conversation again.
		view.rerender(waiting([]));
		expect(view.getByText(t("agents.chat.empty"))).toBeTruthy();
	});

	it("keeps a running turn's rows together when its start is above the page", () => {
		const source = page();
		const row = (
			sequence: number,
			itemId: string,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: "turn-deep",
				clientMessageId: "client-deep",
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		// The page is the tail of a long turn: no turn_started on it.
		source.rows = [
			row(1, "deep-note", {
				type: "message",
				role: "assistant",
				markdown: "reading the config",
			}),
			row(2, "deep-tool", {
				type: "tool",
				toolCallId: "deep-call",
				name: "Read",
				state: "completed",
				input: null,
				output: null,
			}),
			row(3, "deep-answer", {
				type: "message",
				role: "assistant",
				markdown: "found the default",
			}),
		];
		source.finalCursor = { epoch: "timeline-1", sequence: 3 };
		const view = render(
			<TranscriptContents
				page={source}
				active
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);

		const rows = Array.from(
			view.container.querySelectorAll<HTMLElement>(
				"[data-agent-chat-row-anchors]",
			),
		);
		expect(rows).toHaveLength(3);
		expect(rows.map((row) => row.classList.contains("pb-2"))).toEqual([
			true,
			true,
			false,
		]);
		expect(rows[2]?.classList).toContain("pb-chat-turn");
	});

	it("renders pasted attachments as images and hides the file references", async () => {
		mocks.readChatAttachment.mockReset().mockResolvedValue({
			mime: "image/png",
			dataB64: "aGk=",
		});
		const source = page();
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "user-attachment",
					turnId: "turn-1",
					clientMessageId: "client-1",
					providerMessageId: null,
					body: {
						type: "message",
						role: "user",
						markdown:
							"what is this?\n\nRead the attached image 1 before starting: /home/x/.dure/chat-attachments/session-1/1-shot.png",
					},
					createdAtMs: 5,
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(view.getByText("what is this?")).toBeTruthy();
		expect(view.queryByText(/Read the attached image/)).toBeNull();
		revealAttachments();
		const image = await view.findByAltText("1-shot.png");
		expect(image.getAttribute("src")).toBe("data:image/png;base64,aGk=");
		expect(mocks.readChatAttachment).toHaveBeenCalledWith(
			"/home/x/.dure/chat-attachments/session-1/1-shot.png",
		);
	});

	it("marks dure send input apart from what the person typed", () => {
		const source = page();
		const message = (itemId: string, markdown: string, sequence: number) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: `turn-${sequence}`,
				clientMessageId: null,
				providerMessageId: null,
				body: { type: "message" as const, role: "user" as const, markdown },
				createdAtMs: sequence,
			},
		});
		source.rows = [
			message("sent", "[dure send · from Review worker] build is green", 1),
			message("labelled", "[dure send · unregistered · label ci-bot] deploy", 2),
			message("typed", "approve the spend", 3),
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const captions = [...view.container.querySelectorAll("[data-dure-send]")];
		expect(captions.map((caption) => caption.textContent)).toEqual([
			t("agents.chat.dureSend.fromAgent", { name: "Review worker" }),
			t("agents.chat.dureSend.label", {
				sender: t("agents.chat.dureSend.unregistered"),
				label: "ci-bot",
			}),
		]);
		expect(captions[0].getAttribute("title")).toBe(
			t("agents.chat.dureSend.hint"),
		);
		expect(view.getByText("build is green")).toBeTruthy();
		expect(view.getByText("deploy")).toBeTruthy();
		expect(view.queryByText(/\[dure send/)).toBeNull();
		const typed = view.getByText("approve the spend");
		expect(typed.closest("article")?.querySelector("[data-dure-send]")).toBeNull();
	});

	it("leaves the boxes a message sits in out of a selection, and what they hold in", () => {
		// WebKit paints a selection that runs past a message's words across
		// its row, and lets it end in the empty row after the last message: a
		// bar under the person's message, just above the box (#2858).
		const source = page();
		source.hasMore = true;
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "sent",
					turnId: "turn-1",
					clientMessageId: null,
					providerMessageId: null,
					body: { type: "message", role: "user", markdown: "run the smoke again" },
					createdAtMs: 1,
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const boxes = [...view.container.querySelectorAll("[data-layout-only]")];
		// The header, the message's row and the empty row that ends the
		// conversation.
		expect(boxes).toHaveLength(3);
		expect(
			boxes[0].contains(
				view.getByRole("button", { name: t("agents.chat.loadEarlierHistory") }),
			),
		).toBe(true);
		expect(boxes[1].contains(view.getByText("run the smoke again"))).toBe(true);
		expect(boxes[2].childElementCount).toBe(0);
		// The global rule that makes nothing selectable is !important in the
		// base layer: only a rule there lifts a box out of a selection.
		const css = readFileSync("src/index.css", "utf8");
		const base = css.slice(css.indexOf("@layer base {"));
		const declarations = (selector: string) => {
			const at = base.indexOf(`${selector} {`);
			return at < 0 ? null : base.slice(at, base.indexOf("}", at));
		};
		const box = declarations("body [data-selectable] [data-layout-only]");
		const inside = declarations("body [data-selectable] [data-layout-only] *");
		expect(box).toContain("-webkit-user-select: none !important;");
		expect(box).toContain(" user-select: none !important;");
		expect(inside).toContain("-webkit-user-select: text !important;");
		expect(inside).toContain(" user-select: text !important;");
		// Both stay inside the layer, and the box rule comes last.
		const layerEnd = base.indexOf("\n}");
		expect(base.indexOf("body [data-selectable] [data-layout-only] {")).toBeLessThan(layerEnd);
		expect(base.indexOf("body [data-selectable] [data-layout-only] * {")).toBeLessThan(
			base.indexOf("body [data-selectable] [data-layout-only] {"),
		);
	});

	it("releases attachment data with the mounted transcript", async () => {
		mocks.readChatAttachment.mockReset().mockResolvedValue({
			mime: "image/png",
			dataB64: "aGk=",
		});
		const source = page();
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "user-attachment-lifetime",
					turnId: "turn-1",
					clientMessageId: "client-1",
					providerMessageId: null,
					body: {
						type: "message",
						role: "user",
						markdown:
							"Read the attached image 1 before starting: /home/x/.dure/chat-attachments/session-1/lifetime.png",
					},
					createdAtMs: 5,
				},
			},
		];
		const renderTranscript = () =>
			render(
				<TranscriptContents
					page={source}
					loadingOlder={false}
					onLoadOlder={async () => {}}
				/>,
			);

		const first = renderTranscript();
		revealAttachments();
		await first.findByAltText("lifetime.png");
		first.unmount();
		const second = renderTranscript();
		revealAttachments();
		await second.findByAltText("lifetime.png");

		expect(mocks.readChatAttachment).toHaveBeenCalledTimes(2);
	});

	it("says in one line that an attachment cannot be shown, with no tile", async () => {
		mocks.readChatAttachment.mockRejectedValue(new Error("gone"));
		const source = page();
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "user-attachment-missing",
					turnId: "turn-1",
					clientMessageId: "client-1",
					providerMessageId: null,
					body: {
						type: "message",
						role: "user",
						markdown:
							"Read the attached image 1 before starting: /home/x/.dure/chat-attachments/session-1/2-gone.png",
					},
					createdAtMs: 5,
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		revealAttachments();
		await waitFor(() =>
			expect(unavailableLine()).toBe(t("agents.chat.image.unavailable")),
		);
		expect(view.container.querySelector("img, [aria-busy]")).toBeNull();
	});

	/** A person's message holding pasted images from transcript record
	 * `record`; the image reads keep a record they have read, so each test
	 * names its own. */
	function pastedImagePage(
		markdown: string,
		pasteIds: number[],
		record: number,
		size?: { width: number; height: number },
	) {
		const source = page();
		source.rows[0]!.item.body = {
			type: "message",
			role: "user",
			markdown,
			images: pasteIds.map((pasteId, index) => ({
				source: {
					kind: "provider_transcript",
					provider: "claude",
					conversationId: "conversation-1",
					record,
					index,
				},
				...(size ? { size } : {}),
				pasteId,
			})),
		};
		return source;
	}

	const pasted = (number: number) => t("agents.chat.image.pasted", { number });
	const openLabel = (number: number) =>
		t("agents.chat.image.open", { name: pasted(number) });

	it("shows a pasted image in place of its token and opens it in the image viewer", async () => {
		mocks.readProviderTranscriptImages
			.mockReset()
			.mockResolvedValue([{ mime: "image/png", dataB64: "aGk=" }]);
		const view = render(
			<TranscriptContents
				page={pastedImagePage("[Image #1] [Image #2] what is this?", [1], 40)}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		// The token of the shown image leaves; one with no image stays.
		expect(view.getByText("[Image #2] what is this?")).toBeTruthy();
		expect(view.queryByText(/\[Image #1\]/)).toBeNull();
		expect(mocks.readProviderTranscriptImages).not.toHaveBeenCalled();
		revealAttachments();
		const thumbnail = await view.findByAltText(pasted(1));
		expect(thumbnail.getAttribute("src")).toBe("data:image/png;base64,aGk=");
		expect(mocks.readProviderTranscriptImages).toHaveBeenCalledWith(
			"claude",
			"conversation-1",
			40,
		);
		const open = view.getByRole("button", { name: openLabel(1) });
		open.focus();
		fireEvent.click(open);
		const viewer = await view.findByRole("dialog");
		expect(viewer.querySelector("img")?.getAttribute("src")).toBe(
			"data:image/png;base64,aGk=",
		);
		expect(
			view.getByRole("button", { name: t("panels.imageViewer.zoomIn") }),
		).toBeTruthy();
		// The viewer shows the bytes the thumbnail read.
		expect(mocks.readProviderTranscriptImages).toHaveBeenCalledTimes(1);
		// Closing it gives focus back to the thumbnail, so Esc goes on to
		// close what holds the conversation.
		fireEvent.keyDown(viewer, { key: "Escape" });
		await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
		await waitFor(() =>
			expect(document.activeElement).toBe(
				view.getByRole("button", { name: openLabel(1) }),
			),
		);
	});

	it("steps through the conversation's pictures across its messages with the arrows and keys", async () => {
		const bytes: Record<number, { mime: string; dataB64: string }[]> = {
			60: [
				{ mime: "image/png", dataB64: "b25l" },
				{ mime: "image/png", dataB64: "dHdv" },
			],
			61: [{ mime: "image/png", dataB64: "dGhyZWU=" }],
		};
		mocks.readProviderTranscriptImages
			.mockReset()
			.mockImplementation(async (_provider: string, _conversation: string, record: number) => bytes[record]);
		// Three pictures in two messages.
		const source = pastedImagePage("[Image #1] [Image #2] first", [1, 2], 60);
		const first = source.rows[0]!;
		source.rows.push({
			cursor: { ...first.cursor, sequence: first.cursor.sequence + 1 },
			item: {
				...first.item,
				itemId: `${first.item.itemId}-second`,
				body: {
					type: "message",
					role: "user",
					markdown: "[Image #3] second",
					images: [
						{
							source: {
								kind: "provider_transcript",
								provider: "claude",
								conversationId: "conversation-1",
								record: 61,
								index: 0,
							},
							pasteId: 3,
						},
					],
				},
			},
		});
		const view = render(
			<TranscriptContents page={source} loadingOlder={false} onLoadOlder={async () => {}} />,
		);
		revealAttachments();
		fireEvent.click(await view.findByRole("button", { name: openLabel(2) }));
		const viewer = await view.findByRole("dialog");
		const shown = () => viewer.querySelector("img")?.getAttribute("src");
		const position = () => viewer.querySelector('[data-slot="picture-position"]')?.textContent;
		const at = (index: number) => t("agents.chat.image.position", { index, count: 3 });
		const arrow = (side: "previous" | "next") =>
			view.queryByRole("button", { name: t(`agents.chat.image.${side}`) });
		await waitFor(() => expect(shown()).toBe("data:image/png;base64,dHdv"));
		expect(position()).toBe(at(2));

		// The arrow steps into the next message; the last has none after it.
		fireEvent.click(arrow("next")!);
		await waitFor(() => expect(shown()).toBe("data:image/png;base64,dGhyZWU="));
		expect(position()).toBe(at(3));
		expect(arrow("next")).toBeNull();
		expect(arrow("previous")).toBeTruthy();

		// Left steps back, and stops at the first, which has no arrow before it.
		fireEvent.keyDown(viewer, { key: "ArrowLeft" });
		await waitFor(() => expect(position()).toBe(at(2)));
		fireEvent.keyDown(viewer, { key: "ArrowLeft" });
		await waitFor(() => expect(shown()).toBe("data:image/png;base64,b25l"));
		expect(position()).toBe(at(1));
		expect(arrow("previous")).toBeNull();
		fireEvent.keyDown(viewer, { key: "ArrowLeft" });
		expect(position()).toBe(at(1));
		fireEvent.keyDown(viewer, { key: "ArrowRight" });
		await waitFor(() => expect(position()).toBe(at(2)));
		fireEvent.click(arrow("previous")!);
		await waitFor(() => expect(position()).toBe(at(1)));
	});

	it("wraps several pasted images as one row and counts those that cannot show in one line", async () => {
		mocks.readProviderTranscriptImages
			.mockReset()
			.mockResolvedValue([
				{ mime: "image/png", dataB64: "aGk=" },
				null,
				{ mime: "image/png", dataB64: "bm90IGFuIGltYWdl" },
			]);
		const view = render(
			<TranscriptContents
				page={pastedImagePage(
					"[Image #1] [Image #2] [Image #3]",
					[1, 2, 3],
					41,
				)}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const images = view.container.querySelector('[data-slot="message-images"]');
		expect(images?.querySelectorAll("[aria-busy]")).toHaveLength(3);
		revealAttachments();
		await waitFor(() =>
			expect(unavailableLine()).toBe(t("agents.chat.image.unavailable")),
		);
		// One read for the whole message.
		expect(mocks.readProviderTranscriptImages).toHaveBeenCalledTimes(1);
		// Bytes the view cannot decode are no better than none.
		fireEvent.error(await view.findByAltText(pasted(3)));
		await waitFor(() =>
			expect(unavailableLine()).toBe(
				t("agents.chat.image.unavailableCount", { count: 2 }),
			),
		);
		expect(
			[...view.container.querySelectorAll("img")].map(({ alt }) => alt),
		).toEqual([pasted(1)]);
		// A message of only pictures has no bubble around them.
		expect(images?.closest("article")?.dataset.frame).toBe("pictures");
	});

	it("holds each image's final box before its bytes arrive", async () => {
		mocks.readProviderTranscriptImages
			.mockReset()
			.mockResolvedValue([{ mime: "image/png", dataB64: "aGk=" }]);
		const view = render(
			<TranscriptContents
				page={pastedImagePage("[Image #1] the chart", [1], 42, {
					width: 960,
					height: 540,
				})}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const placeholder = view.getByLabelText(pasted(1));
		expect([placeholder.style.width, placeholder.style.height]).toEqual([
			"14.25rem",
			"8rem",
		]);
		revealAttachments();
		const frame = await view.findByRole("button", { name: openLabel(1) });
		expect([frame.style.width, frame.style.height]).toEqual([
			"14.25rem",
			"8rem",
		]);
	});

	it("quiets an earlier message's words and fill but never its pictures", () => {
		const source = pastedImagePage("[Image #1] earlier", [1], 43);
		const earlier = source.rows[0]!;
		source.rows = [
			{ ...earlier, item: { ...earlier.item, turnId: "turn-1" } },
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					...earlier.item,
					itemId: "newest",
					turnId: "turn-2",
					body: { type: "message", role: "user", markdown: "newest" },
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const words = view.getByText("earlier");
		expect(words.className).toContain("opacity-60");
		const bubble = words.closest("article") as HTMLElement;
		expect(bubble.className).not.toContain("opacity-60");
		const picture = view.getByLabelText(pasted(1));
		expect(picture.closest(".opacity-60")).toBeNull();
		expect(view.getByText("newest").className).not.toContain("opacity-60");
	});

	it("keeps the bubble around pictures that come with words", () => {
		const view = render(
			<TranscriptContents
				page={pastedImagePage("[Image #1] what is this?", [1], 44)}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(
			view.getByText("what is this?").closest("article")?.dataset.frame,
		).toBe("sent");
	});

	it("sets a person's message in a flex row, so a selection stays in its bubble", () => {
		// WebKit paints the space beside selected lines out to the nearest box
		// that bounds a selection. A flex item does; a block pushed right by its
		// margin does not, and the selection ran to the conversation's left
		// edge (#2858).
		const source = page();
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "sent",
					turnId: "turn-1",
					clientMessageId: null,
					providerMessageId: null,
					body: {
						type: "message",
						role: "user",
						markdown: "first line\nsecond line",
					},
					createdAtMs: 1,
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const bubble = view.getByText(/first line/).closest("article") as HTMLElement;
		expect(bubble.parentElement?.classList.contains("flex")).toBe(true);
		expect(bubble.classList.contains("ml-auto")).toBe(false);
	});

	it("shows a message its agent holds as queued until the agent takes it up", () => {
		const source = page();
		const turn = { turnId: "turn-held", clientMessageId: "client-held" };
		const row = (
			sequence: number,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `held-${sequence}`,
				turnId: body.type === "message" ? turn.turnId : null,
				clientMessageId: turn.clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		const state = (sequence: number, value: string) =>
			row(sequence, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "prompt_state",
				value: { state: value },
			});
		source.rows = [
			row(2, { type: "message", role: "user", markdown: "run the tests" }),
			state(3, "waiting"),
		];
		source.activeTurn = turn;
		source.finalCursor = { epoch: "timeline-1", sequence: 3 };
		const transcript = (rendered: AgentTimelinePageV1) => (
			<TranscriptContents
				page={rendered}
				active
				shimmerTurn={turn}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>
		);
		const view = render(transcript(source));
		const bubble = () =>
			view.getByText("run the tests").closest("article")?.dataset.frame;
		expect(bubble()).toBe("queued");
		expect(view.getByText(t("agents.chat.queuedInput"))).toBeTruthy();
		// Nothing claims a response the agent has not started.
		expect(view.queryByText(t("agents.chat.streaming"))).toBeNull();

		const takenUp = {
			...source,
			rows: [...source.rows, state(4, "started")],
			finalCursor: { epoch: "timeline-1", sequence: 4 },
		};
		view.rerender(transcript(takenUp));
		expect(bubble()).toBe("sent");
		expect(view.queryByText(t("agents.chat.queuedInput"))).toBeNull();
		expect(view.getByText(t("agents.chat.streaming"))).toBeTruthy();
	});

	it("gives every message its agent still holds one tone, however early", () => {
		const source = page();
		const turn = { turnId: "turn-held", clientMessageId: "client-held" };
		const row = (
			sequence: number,
			clientMessageId: string,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `held-${sequence}`,
				turnId: body.type === "message" ? turn.turnId : null,
				clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		const user = (sequence: number, id: string, markdown: string) =>
			row(sequence, id, { type: "message", role: "user", markdown });
		const waiting = (sequence: number, id: string) =>
			row(sequence, id, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "prompt_state",
				value: { state: "waiting" },
			});
		source.rows = [
			user(2, turn.clientMessageId, "run the tests"),
			user(3, "steer-1", "skip the slow ones"),
			waiting(4, "steer-1"),
			user(5, "steer-2", "then summarize"),
			waiting(6, "steer-2"),
		];
		source.activeTurn = turn;
		source.finalCursor = { epoch: "timeline-1", sequence: 6 };
		const view = render(
			<TranscriptContents
				page={source}
				active
				shimmerTurn={turn}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const words = (text: string) => view.getByText(text);
		for (const held of ["skip the slow ones", "then summarize"]) {
			expect(words(held).closest("article")?.dataset.frame).toBe("queued");
			expect(words(held).className).not.toContain("opacity-60");
		}
		// The turn's own message was taken up, so it is an earlier one.
		expect(words("run the tests").className).toContain("opacity-60");
	});

	it("shows elapsed time since the live turn's user message while active", () => {
		vi.useFakeTimers();
		vi.setSystemTime(95_000);
		try {
			const source = page();
			source.rows = [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "user-live",
						turnId: "turn-live",
						clientMessageId: "client-live",
						providerMessageId: null,
						body: { type: "message", role: "user", markdown: "go" },
						createdAtMs: 10_000,
					},
				},
			];
			const view = render(
				<TranscriptContents
					page={source}
					active
					loadingOlder={false}
					onLoadOlder={async () => {}}
				/>,
			);
			expect(view.getByText(formatWorkedDuration(85_000))).toBeTruthy();
		} finally {
			vi.useRealTimers();
		}
	});

	it("pauses elapsed time while the workspace is inactive or the window is hidden", () => {
		vi.useFakeTimers();
		vi.setSystemTime(95_000);
		const roleStore = new TerminalPresentationRoleStore();
		let view: ReturnType<typeof render> | undefined;
		try {
			const source = page();
			source.rows = [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "user-live",
						turnId: "turn-live",
						clientMessageId: "client-live",
						providerMessageId: null,
						body: { type: "message", role: "user", markdown: "go" },
						createdAtMs: 10_000,
					},
				},
			];
			const route = (active: boolean) => (
				<WorkspaceRuntimeProvider
					desktopId="desktop-1"
					active={active}
					presentationRoleStore={roleStore}
					commitLayout={() => true}
				>
					<TranscriptContents
						page={source}
						active
						loadingOlder={false}
						onLoadOlder={async () => {}}
					/>
				</WorkspaceRuntimeProvider>
			);
			view = render(route(true));
			// An initial scroll to the last row takes two stable frames in 3.15.
			act(() => {
				vi.advanceTimersToNextFrame();
				vi.advanceTimersToNextFrame();
			});
			expect(view.getByText(formatWorkedDuration(85_000))).toBeTruthy();
			expect(vi.getTimerCount()).toBe(1);

			act(() => {
				vi.advanceTimersByTime(1_000);
			});
			expect(view.getByText(formatWorkedDuration(86_000))).toBeTruthy();

			act(() => {
				view?.rerender(route(false));
			});
			expect(vi.getTimerCount()).toBe(0);

			act(() => {
				vi.advanceTimersByTime(4_000);
			});
			expect(view.getByText(formatWorkedDuration(86_000))).toBeTruthy();

			act(() => {
				view?.rerender(route(true));
			});
			expect(view.getByText(formatWorkedDuration(90_000))).toBeTruthy();
			expect(vi.getTimerCount()).toBe(1);

			act(() => {
				vi.advanceTimersByTime(1_000);
			});
			expect(view.getByText(formatWorkedDuration(91_000))).toBeTruthy();
			const visibility = vi.spyOn(document, "visibilityState", "get");
			visibility.mockReturnValue("hidden");
			act(() => {
				document.dispatchEvent(new Event("visibilitychange"));
			});
			expect(vi.getTimerCount()).toBe(0);
			act(() => vi.advanceTimersByTime(3_000));
			expect(view.getByText(formatWorkedDuration(91_000))).toBeTruthy();
			visibility.mockReturnValue("visible");
			act(() => {
				document.dispatchEvent(new Event("visibilitychange"));
			});
			expect(view.getByText(formatWorkedDuration(94_000))).toBeTruthy();
			expect(vi.getTimerCount()).toBe(1);
		} finally {
			view?.unmount();
			vi.useRealTimers();
		}
	});

	it.each([
		["a reply that quotes the agent's person", "Wait"],
		["a reply to a message that cannot be quoted", null],
	])("shows the quote above the recorded words of %s", (name, excerpt) => {
		const reply = workMessages.messages.find((message) => message.case === name);
		if (!reply) throw new Error("Missing Work reply");
		const source = page();
		source.rows[0].item.body = { type: "message", role: "user", markdown: reply.prompt };
		const view = render(
			<TranscriptContents page={source} loadingOlder={false} onLoadOlder={async () => {}} />,
		);
		const body = view.getByText(reply.body);
		const quote = body.closest("article")?.querySelector("[data-work-reply-quote]");
		expect(quote?.textContent).toBe(excerpt ?? t("team.message.quoteEarlier"));
		expect(quote?.nextElementSibling).toBe(body);
		expect(view.container.textContent).not.toContain("personal workspace");
	});

	it("shows the quoted target inside the user bubble for a Work reply", () => {
		const source = page();
		source.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "work-reply",
					turnId: "turn-1",
					clientMessageId: "team-mention-reply",
					providerMessageId: null,
					body: {
						type: "message",
						role: "user",
						markdown:
							"The user wrote to you in a direct conversation of the user's personal workspace (message 13). " +
							"The person is waiting for your answer. Your final response returns to this conversation automatically " +
							"unless you already wrote to the person after their latest message. You can write directly with " +
							"`dure notify -- <text>`. If you do after their latest message, send your final answer with it too. " +
							"An answer kept in this conversation is there for the person to read, even when no app or phone could be " +
							"notified: the command's receipt says both, and a kept answer is never sent again. If the answer takes " +
							"longer than about a minute, first say in one line what you are going to check. It approves nothing.\n\n" +
							'In reply to your "The release can go out tomorrow":\n> Looks good.\n',
					},
					createdAtMs: 1,
				},
			},
		];
		const view = render(
			<TranscriptContents
				page={source}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		const bubble = view.getByText("Looks good.").closest("article") as HTMLElement;
		const quote = bubble.querySelector("[data-work-reply-quote]") as HTMLElement;
		expect(quote).not.toBeNull();
		expect(quote.textContent).toBe("The release can go out tomorrow");
	});
});
