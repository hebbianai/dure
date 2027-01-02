// @vitest-environment jsdom

import { launchPill, launchRow, openLaunchRow, closeLaunchMenu } from "@/test/launchMenu";
import {
	act,
	cleanup,
	createEvent,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { type ComponentProps, useSyncExternalStore } from "react";
import {
	afterEach,
	beforeEach,
	describe,
	expect,
	it,
	onTestFinished,
	vi,
} from "vitest";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import { PaneChatComposer } from "@/test/paneChatComposer";
import type { ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import type { AgentChatSubmission } from "@/lib/agents/chat/agentChatSubmission";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import {
	CHAT_ATTACHMENTS_UNAVAILABLE,
	type ChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { chatInputLatency } from "@/lib/agents/chat/chatInputLatency";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { AgentConversationInvalidationV1 } from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { getForegroundInteractionBudget } from "@/lib/scheduling/foregroundInteractionBudget";
import { getWorkspacePerformanceSnapshot } from "@/lib/workspace/performance/workspacePerformance";
import { useStore } from "@/store";
import { chatComposerSessionFixture as session } from "@/test/chatComposerSessionFixture";
import {
	conversationClientFixture,
	memorySubmissionStore,
} from "@/test/agentConversationClientFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { stubSmallPictureDrawing } from "@/test/smallPictureStub";
import { pastedFile, pastedPicture, pastedPictureLater, webkitClipboard } from "@/test/webkitPaste";
import { buttonDisabled } from "@/qa/buttonDisabled";

const mocks = vi.hoisted(() => ({
	launch: {
		ownerKey: "fixture-runtime",
		loaded: true,
		hydrationError: false,
		model: "gpt-5.6-sol" as string | null,
		effort: "xhigh" as string | null,
		permissionMode: "default" as "default" | "skip_permissions",
		switching: false,
		error: null as string | null,
		switchSelection: vi.fn<AgentRuntimeLaunchSelectionView["switchSelection"]>(
			async () => ({ outcome: "applied" }),
		),
		retryHydration: vi.fn(),
		dismissError: vi.fn(),
	},
}));

afterEach(() => chatInputLatency.resetMeasurements());
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	readText: vi.fn(async () => ""),
	writeText: vi.fn(async () => {}),
}));

vi.mock("@/lib/ipc", () => ({
	saveChatAttachments: vi.fn(async () => ["/saved/image.png"]),
	prepareTrustedSshTarget: vi.fn(async () => ({
		schemaVersion: 1,
		hostId: "host-1",
		host: "devbox.test",
		port: 22,
		user: "dev",
		auth: "key",
		hostKeyFingerprints: ["SHA256:fixture"],
	})),
	uploadSshFilesToTempDirectory: vi.fn(async () => [
		"/tmp/dure-drop-1/image.png",
	]),
}));

const devboxHost = {
	id: "host-1",
	name: "devbox",
	host: "devbox.test",
	port: 22,
	user: "dev",
	auth: "key" as const,
};
const onDevbox: ChatAttachmentTarget = {
	kind: "host",
	hostId: "host-1",
	hostName: "devbox",
};

function resolveLastLaunchSelection(
	source: DureAgentRuntimeLaunchSelectionV1 = {
		model: "gpt-5.6-sol",
		effort: "xhigh",
		permissionMode: "default",
	},
) {
	const calls = mocks.launch.switchSelection.mock.calls;
	const update = calls[calls.length - 1]?.[0];
	if (typeof update !== "function") return update;
	return update(source);
}

describe("ChatComposer foreground scheduling", () => {
	afterEach(() => {
		cleanup();
		vi.restoreAllMocks();
	});

	it("pauses background work at the existing draft input boundary", () => {
		const baseline = performance.now();
		vi.spyOn(performance, "now").mockReturnValue(baseline);
		const budget = getForegroundInteractionBudget();
		expect(budget.isBackgroundPaused()).toBe(false);

		render(<ChatComposer session={session("codex")} disabled={false} />);
		fireEvent.change(screen.getByRole("textbox"), {
			target: { value: "a" },
		});

		// The mocked baseline is a real performance.now() float, so
		// (baseline + 100) - baseline can drift by one ulp.
		expect(budget.backgroundPauseRemainingMs()).toBeCloseTo(100, 6);
	});

	it("reports the existing draft input through its React commit boundary", () => {
		const view = render(
			<ChatComposer session={session("codex")} disabled={false} />,
		);
		fireEvent.change(screen.getByRole("textbox"), {
			target: { value: "a" },
		});

		const snapshot = getWorkspacePerformanceSnapshot();
		expect(snapshot.chatInput).toMatchObject({
			inFlightCount: 1,
			samples: [],
		});

		view.unmount();
		expect(getWorkspacePerformanceSnapshot().chatInput).toMatchObject({
			inFlightCount: 0,
			samples: [],
		});
	});
});

describe("ChatComposer attachments", () => {
	afterEach(() => cleanup());

	it.each(["its runtime changes", "the conversation stops taking files"])("retires a pending image capture when %s", async (change) => {
		const later = pastedPictureLater();
		const value = session("claude");
		const view = render(<ChatComposer session={value} disabled={false} />);
		fireEvent.paste(screen.getByRole("textbox"), later.paste);
		fireEvent.change(screen.getByRole("textbox"), { target: { value: "Describe" } });
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		const next = session("claude");
		if (change === "its runtime changes") next.page!.binding.runtime.runtimeGeneration = "replacement";
		view.rerender(
			<ChatComposer
				session={next}
				disabled={false}
				attachmentTarget={change === "its runtime changes" ? undefined : CHAT_ATTACHMENTS_UNAVAILABLE}
			/>,
		);
		await act(async () => { later.finish(); });
		expect(value.send).not.toHaveBeenCalled();
		expect(next.send).not.toHaveBeenCalled();
		expect(screen.queryByText("image.png")).toBeNull();
	});

	it("retires a file read after the input target changes and returns", async () => {
		let finish!: (bytes: ArrayBuffer) => void;
		const file = { name: "old.txt", size: 3, arrayBuffer: () => new Promise<ArrayBuffer>((resolve) => { finish = resolve; }) };
		const value = session("claude");
		const view = render(<ChatComposer session={value} disabled={false} />);
		fireEvent.drop(screen.getByRole("textbox"), { dataTransfer: { types: ["Files"], files: [file] } });
		const next = session("claude");
		next.page!.binding.runtime.runtimeGeneration = "replacement";
		view.rerender(<ChatComposer session={next} disabled={false} />);
		view.rerender(<ChatComposer session={value} disabled={false} />);
		await act(async () => { finish(new Uint8Array([1, 2, 3]).buffer); });
		expect(screen.queryByText("old.txt")).toBeNull();
	});

	it("waits for image paste before sending the draft once", async () => {
		const later = pastedPictureLater();
		const value = session("claude");
		render(<ChatComposer session={value} disabled={false} />);
		fireEvent.change(screen.getByRole("textbox"), { target: { value: "Describe" } });
		fireEvent.paste(screen.getByRole("textbox"), later.paste);
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		expect(value.send).not.toHaveBeenCalled();
		await act(async () => { later.finish(); });
		expect(value.send).toHaveBeenCalledTimes(1);
		expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe("");
		expect(value.send).toHaveBeenCalledWith(expect.stringContaining("/saved/image.png"), expect.any(Function));
		expect(value.send).toHaveBeenCalledWith(expect.stringContaining("Describe"), expect.any(Function));
	});

	it("captures a pasted image as a removable chip", async () => {
		const value = session("claude");
		render(<ChatComposer session={value} disabled={false} />);
		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
		expect(await screen.findByText("image.png")).toBeTruthy();

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.attachmentRemove") }),
		);
		expect(screen.queryByText("image.png")).toBeNull();
	});

	it("renders a small thumbnail for a pasted image and keeps non-image files as filename chips", async () => {
		const stub = stubSmallPictureDrawing();
		try {
			const value = session("claude");
			render(<ChatComposer session={value} disabled={false} />);
			fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
			fireEvent.drop(screen.getByRole("textbox"), {
				dataTransfer: {
					types: ["Files"],
					files: [pastedFile("notes.pdf", "application/pdf", [0x25, 0x50, 0x44, 0x46])],
				},
			});

			const picture = await screen.findByRole("img", { name: "image.png" });
			const pictureSlot = picture.closest('[data-slot="attachment-picture"]');
			expect(pictureSlot).not.toBeNull();
			expect(picture.getAttribute("title")).toBe("image.png");
			expect(
				document.querySelectorAll('[data-slot="attachment-chip"]'),
			).toHaveLength(1);
			expect(screen.getByText("notes.pdf")).toBeTruthy();

			fireEvent.click(
				within(pictureSlot as HTMLElement).getByRole("button", {
					name: t("agents.chat.attachmentRemove"),
				}),
			);
			expect(screen.queryByRole("img", { name: "image.png" })).toBeNull();
			expect(screen.getByText("notes.pdf")).toBeTruthy();
		} finally {
			stub.restore();
		}
	});

	it("refuses files where the conversation takes none", async () => {
		render(
			<ChatComposer
				session={session("claude")}
				disabled={false}
				attachmentTarget={CHAT_ATTACHMENTS_UNAVAILABLE}
			/>,
		);

		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());

		expect(
			await screen.findByText(t("agents.chat.attachmentUnavailable")),
		).toBeTruthy();
		expect(screen.queryByText("image.png")).toBeNull();
	});

	it("does not deliver files saved on this computer after the conversation stops taking files", async () => {
		const { saveChatAttachments } = await import("@/lib/ipc");
		let finishSave: ((paths: string[]) => void) | undefined;
		vi.mocked(saveChatAttachments).mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finishSave = resolve;
				}),
		);
		const value = session("claude");
		const view = render(<ChatComposer session={value} disabled={false} />);
		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
		await screen.findByText("image.png");
		fireEvent.change(screen.getByRole("textbox"), {
			target: { value: "inspect this" },
		});
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		await vi.waitFor(() => expect(saveChatAttachments).toHaveBeenCalled());

		view.rerender(
			<ChatComposer
				session={value}
				disabled={false}
				attachmentTarget={CHAT_ATTACHMENTS_UNAVAILABLE}
			/>,
		);
		const completeSave = finishSave;
		if (!completeSave) throw new Error("attachment save did not start");
		await act(async () => {
			completeSave(["/saved/image.png"]);
		});

		expect(value.send).not.toHaveBeenCalled();
		expect(
			screen.getByText(t("agents.chat.attachmentUnavailable")),
		).toBeTruthy();
		expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe(
			"inspect this",
		);
	});

	it("sends the message with saved-path references", async () => {
		const { saveChatAttachments } = await import("@/lib/ipc");
		const value = session("claude");
		render(<ChatComposer session={value} disabled={false} />);
		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
		await screen.findByText("image.png");
		fireEvent.change(screen.getByRole("textbox"), {
			target: { value: "look at this" },
		});
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		await vi.waitFor(() => expect(value.send).toHaveBeenCalled());
		expect(saveChatAttachments).toHaveBeenCalledWith(
			"interaction-1",
			expect.any(Array),
		);
		expect(vi.mocked(value.send).mock.calls[0]?.[0]).toBe(
			"look at this\n\nRead the attached image 1 before starting: /saved/image.png",
		);
	});

	it("attaches a file pasted from Finder, saved by Dure, instead of typing its path", async () => {
		const { saveChatAttachments } = await import("@/lib/ipc");
		vi.mocked(saveChatAttachments).mockResolvedValueOnce(["/saved/report.pdf"]);
		const value = session("claude");
		render(<ChatComposer session={value} disabled={false} />);
		const box = screen.getByRole<HTMLTextAreaElement>("textbox");
		const paste = createEvent.paste(box, {
			clipboardData: webkitClipboard({ files: [pastedFile("report.pdf", "application/pdf", [1, 2])] }),
		});
		fireEvent(box, paste);
		expect(paste.defaultPrevented).toBe(true);
		await screen.findByText("report.pdf");
		expect(box.value).toBe("");
		fireEvent.keyDown(box, { key: "Enter" });
		await vi.waitFor(() => expect(value.send).toHaveBeenCalled());
		expect(saveChatAttachments).toHaveBeenLastCalledWith("interaction-1", [{ fileName: "report.pdf", dataB64: "AQI=" }]);
		expect(vi.mocked(value.send).mock.calls[0]?.[0]).toBe("Read the attached file 1 before starting: /saved/report.pdf");
	});

	it("keeps a prepared draft when its runtime is replaced during attachment persistence", async () => {
		const { saveChatAttachments } = await import("@/lib/ipc");
		let finishSaving: ((paths: string[]) => void) | undefined;
		vi.mocked(saveChatAttachments).mockImplementationOnce(
			() =>
				new Promise<string[]>((resolve) => {
					finishSaving = resolve;
				}),
		);
		const original = session("claude");
		const view = render(<ChatComposer session={original} disabled={false} />);
		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
		await screen.findByText("image.png");
		fireEvent.change(screen.getByRole("textbox"), {
			target: { value: "keep this draft" },
		});
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		await vi.waitFor(() => expect(saveChatAttachments).toHaveBeenCalled());

		const replacement = session("claude");
		if (!replacement.page) throw new Error("expected replacement page");
		replacement.page.binding.interactionSessionId = "interaction-2";
		replacement.page.binding.bindingRevision = 2;
		replacement.page.binding.runtime = {
			runtimeGeneration: "runtime-2",
			providerEpoch: "query-2",
		};
		view.rerender(<ChatComposer session={replacement} disabled={false} />);
		await act(async () => {
			finishSaving?.(["/saved/image.png"]);
			await Promise.resolve();
		});

		expect(original.send).not.toHaveBeenCalled();
		expect(replacement.send).not.toHaveBeenCalled();
		expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe(
			"keep this draft",
		);
		expect(screen.getByText("image.png")).toBeTruthy();
	});
});

describe("ChatComposer attachments for an agent on a Host", () => {
	beforeEach(async () => {
		const { saveChatAttachments, uploadSshFilesToTempDirectory } = await import("@/lib/ipc");
		vi.mocked(saveChatAttachments).mockClear();
		vi.mocked(uploadSshFilesToTempDirectory).mockClear();
		useStore.setState({ sshHosts: [{ ...devboxHost }] });
	});
	afterEach(() => cleanup());

	async function attachAndSend(value: AgentChatSessionView, text: string) {
		const view = render(
			<ChatComposer
				session={value}
				disabled={false}
				attachmentTarget={onDevbox}
			/>,
		);
		fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
		await screen.findByText("image.png");
		fireEvent.change(screen.getByRole("textbox"), { target: { value: text } });
		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		return view;
	}

	it("uploads the files to the Host and sends their paths there", async () => {
		const { saveChatAttachments, uploadSshFilesToTempDirectory } = await import("@/lib/ipc");
		const value = session("claude");
		await attachAndSend(value, "look at this");
		await vi.waitFor(() => expect(value.send).toHaveBeenCalled());
		expect(uploadSshFilesToTempDirectory).toHaveBeenCalledWith(
			expect.objectContaining({ host: "devbox.test", user: "dev" }),
			[expect.objectContaining({ fileName: "image.png" })],
		);
		expect(saveChatAttachments).not.toHaveBeenCalled();
		expect(vi.mocked(value.send).mock.calls[0]?.[0]).toBe(
			"look at this\n\nRead the attached image 1 before starting: /tmp/dure-drop-1/image.png",
		);
	});

	it("says the files are uploading, and keeps them in place, until they are there", async () => {
		const { uploadSshFilesToTempDirectory: upload } = await import("@/lib/ipc");
		let finish!: (paths: string[]) => void;
		vi.mocked(upload).mockImplementationOnce(
			() => new Promise<string[]>((resolve) => { finish = resolve; }),
		);
		const value = session("claude");
		await attachAndSend(value, "look at this");
		const status = await screen.findByRole("status");
		expect(status.textContent).toBe(
			t("agents.chat.attachmentUploading", { host: "devbox" }),
		);
		expect(screen.getByText("image.png")).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") }),
		).toBeNull();
		await act(async () => {
			finish(["/tmp/dure-drop-1/image.png"]);
		});
		await vi.waitFor(() => expect(value.send).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole("status")).toBeNull();
		expect(screen.queryByText("image.png")).toBeNull();
	});

	it("names the Host when an upload fails and keeps the message and its files to send again", async () => {
		const { uploadSshFilesToTempDirectory: upload } = await import("@/lib/ipc");
		vi.mocked(upload).mockRejectedValueOnce(
			"dropped_files_remote_directory_create_failed: mktemp: Permission denied",
		);
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const value = session("claude");
		await attachAndSend(value, "look at this");
		const sentence = await screen.findByText(
			t("agents.chat.attachmentUploadFailed", { host: "devbox" }),
		);
		// Only the sentence is the alert's; the system's words follow it,
		// quieter, and the command's code stays in the log.
		const cause = screen.getByText("mktemp: Permission denied");
		expect(sentence.contains(cause)).toBe(true);
		expect(cause.className).toContain("text-muted-foreground");
		expect(sentence.textContent).not.toContain("dropped_files_");
		expect(warn).toHaveBeenCalledWith(
			"[chat] attachments not saved",
			"dropped_files_remote_directory_create_failed: mktemp: Permission denied",
		);
		warn.mockRestore();
		expect(value.send).not.toHaveBeenCalled();
		expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe(
			"look at this",
		);
		expect(screen.getByText("image.png")).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.chat.attachmentRemove") }),
		).toBeTruthy();

		fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
		await vi.waitFor(() => expect(value.send).toHaveBeenCalledTimes(1));
		expect(upload).toHaveBeenCalledTimes(2);
	});

	it("does not send files uploaded to a Host the agent no longer runs on", async () => {
		const { uploadSshFilesToTempDirectory: upload } = await import("@/lib/ipc");
		let finish!: (paths: string[]) => void;
		vi.mocked(upload).mockImplementationOnce(
			() => new Promise<string[]>((resolve) => { finish = resolve; }),
		);
		const value = session("claude");
		const view = await attachAndSend(value, "look at this");
		await vi.waitFor(() => expect(upload).toHaveBeenCalled());
		view.rerender(
			<ChatComposer
				session={value}
				disabled={false}
				attachmentTarget={{ kind: "host", hostId: "host-2", hostName: "build" }}
			/>,
		);
		await act(async () => {
			finish(["/tmp/dure-drop-1/image.png"]);
		});
		expect(value.send).not.toHaveBeenCalled();
		expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe(
			"look at this",
		);
		expect(screen.getByText("image.png")).toBeTruthy();
	});
});

describe("ChatComposer waiting messages", () => {
	beforeEach(() => {
		const language = currentLang();
		setLang("en");
		onTestFinished(() => setLang(language));
	});
	afterEach(() => cleanup());

	function waiting(count: number) {
		const value = session("claude");
		value.activeTurn = { turnId: "turn", clientMessageId: "running" };
		value.queuedMessages = Array.from({ length: count }, (_, i) => ({
			clientMessageId: `q-${i}`,
			sequence: i + 1,
			preview: `Follow up ${i}`,
		}));
		return value;
	}

	it.each([0, 1, 3])("shows %i messages inline without a disclosure", (count) => {
		render(<ChatComposer session={waiting(count)} disabled={false} />);
		expect(screen.queryAllByText(/^Follow up/)).toHaveLength(count);
		expect(screen.queryByRole("button", { name: /messages waiting/ })).toBeNull();
		expect(!!screen.queryByText(t("agents.chat.queuedHint"))).toBe(count > 0);
	});

	it.each([4, 120])("opens and scrolls %i messages without acting on the session", (count) => {
		const value = waiting(count);
		value.queueMessage = vi.fn(async () => {});
		const onKeyDown = vi.fn();
		render(
			<div onKeyDown={onKeyDown}>
				<ChatComposer session={value} disabled={false} />
			</div>,
		);
		const line = screen.getByRole("button", { name: `${count} messages waiting`, expanded: false });
		expect(screen.queryByText("Follow up 0")).toBeNull();
		expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();
		expect(screen.getByRole("button", { name: t("agents.chat.queuedInterruptSend") })).toBeTruthy();
		fireEvent.click(line);
		expect(line.getAttribute("aria-expanded")).toBe("true");
		const list = screen.getByRole("region", { name: line.textContent! });
		expect(list.tabIndex).toBe(0);
		expect(within(list).getAllByText(/^Follow up/)).toHaveLength(count);
		list.focus();
		fireEvent.scroll(list, { target: { scrollTop: 40 } });
		fireEvent.keyDown(list, { key: "Escape" });
		expect(document.activeElement).toBe(line);
		expect(line.getAttribute("aria-expanded")).toBe("false");
		fireEvent.keyDown(line, { key: "Escape" });
		expect(onKeyDown).not.toHaveBeenCalled();
		fireEvent.click(line);
		fireEvent.click(line);
		expect(screen.queryByText("Follow up 0")).toBeNull();
		for (const action of Object.values(value).filter(vi.isMockFunction)) {
			expect(action).not.toHaveBeenCalled();
		}
	});

	it("counts only loaded rows and fetches another page only on Load more", () => {
		const value = waiting(64);
		value.queuedMoreAfter = 207;
		render(<ChatComposer session={value} disabled={false} />);
		const more = { name: t("agents.chat.queuedMore") };
		expect(screen.queryByRole("button", more)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "64+ messages waiting" }));
		const list = screen.getByRole("region", { name: "64+ messages waiting" });
		fireEvent.scroll(list);
		expect(value.loadMoreQueued).not.toHaveBeenCalled();
		fireEvent.click(within(list).getByRole("button", more));
		expect(value.loadMoreQueued).toHaveBeenCalledOnce();
		expect(value.send).not.toHaveBeenCalled();
	});

	it("lets a long queue summary wrap at the usual size without cutting off the wait", () => {
		const value = waiting(120);
		value.queuedMoreAfter = 120;
		const page = value.page!;
		page.rows = [{
			...page.rows[0]!,
			item: {
				...page.rows[0]!.item,
				clientMessageId: "q-0",
				body: { type: "queued_input", state: "queued" },
				createdAtMs: Date.now() - 12 * 3_600_000,
			},
		}];
		render(<ChatComposer session={value} disabled={false} />);
		const line = screen.getByRole("button", { name: "120+ messages waiting, the oldest for 12 hr" });
		expect([...line.classList]).toEqual(
			expect.arrayContaining(["h-auto", "text-left", "whitespace-normal", "text-xs"]),
		);
		expect(line.querySelector(".truncate, .text-meta")).toBeNull();
	});

	it("keeps notices visible when closed and counts a pending edit just once", () => {
		const value = waiting(12);
		value.pendingQueueEdits = [{ clientMessageId: "q-1", preview: "Restoring" }];
		value.queuedMessages[10]!.notice = { kind: "account_move", revision: "1" };
		render(<ChatComposer session={value} disabled={false} />);
		const dismiss = { name: t("agents.chat.notice.dismiss") };
		const line = screen.getByRole("button", { name: "12 messages waiting", expanded: false });
		expect(screen.getByRole("button", dismiss)).toBeTruthy();
		fireEvent.click(line);
		expect(screen.getByText(t("agents.chat.queuedEditPending"))).toBeTruthy();
		expect(screen.getByText("Restoring")).toBeTruthy();
		expect(screen.queryByText("Follow up 1")).toBeNull();
		expect(screen.getAllByRole("button", dismiss)).toHaveLength(1);
		fireEvent.click(screen.getAllByRole("button", { name: t("agents.chat.queuedEdit") })[0]!);
		expect(value.dequeueMessage).toHaveBeenCalledWith("q-1", expect.any(Function));
		fireEvent.click(screen.getAllByRole("button", { name: t("agents.chat.queuedRemove") })[1]!);
		expect(value.dequeueMessage).toHaveBeenCalledWith("q-0");
		fireEvent.click(line);
		fireEvent.click(screen.getByRole("button", dismiss));
		expect(value.dequeueMessage).toHaveBeenCalledWith("q-10");
	});

	it("keeps the open list in place as rows change and returns focus to the input when it empties", () => {
		const view = (count: number) => <ChatComposer session={waiting(count)} disabled={false} />;
		const { rerender } = render(view(12));
		fireEvent.click(screen.getByRole("button", { name: "12 messages waiting" }));
		const list = screen.getByRole("region", { name: "12 messages waiting" });
		list.scrollTop = 72;
		rerender(view(14));
		rerender(view(11));
		expect(screen.getByRole("region", { name: "11 messages waiting" })).toBe(list);
		expect(list.scrollTop).toBe(72);
		within(list).getAllByRole("button")[0]!.focus();
		rerender(view(0));
		expect(document.activeElement).toBe(screen.getByRole("textbox"));
	});

	it("holds the first visible row when messages above it leave and return", () => {
		const value = waiting(12);
		const view = (start: number) => (
			<ChatComposer session={{ ...value, queuedMessages: value.queuedMessages.slice(start) }} disabled={false} />
		);
		const { rerender } = render(view(0));
		fireEvent.click(screen.getByRole("button", { name: "12 messages waiting" }));
		const list = screen.getByRole("region", { name: "12 messages waiting" });
		list.getBoundingClientRect = () => new DOMRect(0, 100, 280, 112);
		for (const row of list.children) {
			row.getBoundingClientRect = () => {
				const index = [...list.children].indexOf(row);
				return new DOMRect(0, 100 + index * 24 - list.scrollTop, 280, 20);
			};
		}
		// The fifth row is partially visible, with seven pixels above the list.
		fireEvent.scroll(list, { target: { scrollTop: 103 } });
		rerender(view(2));
		expect(list.scrollTop).toBe(55);
		rerender(view(0));
		expect(list.scrollTop).toBe(103);
		fireEvent.scroll(list, { target: { scrollTop: 0 } });
		rerender(view(2));
		rerender(view(0));
		expect(list.scrollTop).toBe(0);
		expect(list.classList.contains("[overflow-anchor:none]")).toBe(true);
	});

	it.each(["summary", "list"])("keeps focus from the %s and the open choice across the three-row boundary", (from) => {
		const view = (count: number) => <ChatComposer session={waiting(count)} disabled={false} />;
		const { rerender } = render(view(4));
		const line = screen.getByRole("button", { name: "4 messages waiting" });
		fireEvent.click(line);
		const target = from === "summary" ? line : screen.getByRole("region", { name: "4 messages waiting" });
		target.focus();
		expect(document.activeElement).toBe(target);
		rerender(view(3));
		expect(screen.queryByRole("button", { name: /messages waiting/ })).toBeNull();
		expect(screen.getAllByText(/^Follow up/)).toHaveLength(3);
		expect(document.activeElement).toBe(screen.getByRole("textbox"));
		rerender(view(4));
		expect(screen.getByRole("button", { name: "4 messages waiting", expanded: true })).toBeTruthy();
		expect(document.activeElement).toBe(screen.getByRole("textbox"));
	});

	it("updates the oldest wait on the shared clock even if a newer input took first place", () => {
		vi.useFakeTimers();
		onTestFinished(() => {
			vi.useRealTimers();
		});
		const value = waiting(12);
		const page = value.page!;
		page.rows = ["q-1", "q-0"].map((clientMessageId, index) => ({
			cursor: { epoch: "timeline-1", sequence: index + 1 },
			item: {
				...page.rows[0]!.item,
				clientMessageId,
				body: { type: "queued_input", state: "queued" },
				createdAtMs: Date.now() - (5 - index) * 60_000,
			},
		}));
		render(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByRole("button", { name: "12 messages waiting, the oldest for 5 min" })).toBeTruthy();
		act(() => vi.advanceTimersByTime(61_000));
		expect(screen.getByRole("button", { name: "12 messages waiting, the oldest for 6 min" })).toBeTruthy();
	});

	it("uses the oldest queued input's timeline time only when known, in the current language", () => {
		setLang("ko");
		const value = waiting(12);
		const page = value.page!;
		const queued = (id: string, minutes: number): AgentTimelineRowV1 => ({
			...page.rows[0]!,
			item: {
				...page.rows[0]!.item,
				clientMessageId: id,
				body: { type: "queued_input", state: "queued" },
				createdAtMs: Date.now() - minutes * 60_000,
			},
		});
		page.rows = [queued("gone", 20), queued("q-1", 2)];
		const { rerender } = render(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByRole("button", { name: "메시지 12개 대기 중" })).toBeTruthy();
		page.rows = [queued("q-0", 5), ...page.rows];
		rerender(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByRole("button", { name: "메시지 12개 대기 중, 가장 오래된 메시지는 5분째" })).toBeTruthy();
	});
});

describe("ChatComposer queueing", () => {
	afterEach(() => cleanup());
	it("keeps a canceled input recoverable when its edit finishes after a pane move", async () => {
		const value = session("claude");
		const page = { ...value.page!, liveText: [] };
		const routeAuthority = testDureBackendRouteAuthority("backend", "one");
		const intent = {
			schemaVersion: 1 as const,
			interactionSessionId: page.binding.interactionSessionId,
			runtime: page.binding.runtime,
			turnId: "queued-turn",
			clientMessageId: "queued-input",
			input: "Original queued message",
			requestedAtMs: 10,
		};
		page.queuedInputs = {
			interactionSessionId: intent.interactionSessionId,
			inputs: [
				{
					clientMessageId: intent.clientMessageId,
					sequence: 1,
					preview: intent.input,
				},
			],
			nextAfter: null,
		};
		let release!: () => void;
		const response = new Promise<void>((resolve) => {
			release = resolve;
		});
		let canceled = false;
		const client = conversationClientFixture(
			() => page,
			{
				inspectInput: async () => ({
					kind: "queued",
					intent,
					state: canceled ? "canceled" : "queued",
				}),
				cancelQueuedTurn: vi.fn(async () => {
					canceled = true;
					page.queuedInputs!.inputs = [];
					await response;
					return {
						intent,
						state: "canceled" as const,
						timelineCursor: { epoch: page.binding.timelineEpoch, sequence: 2 },
					};
				}),
			},
			routeAuthority,
		);
		const { store, stored } = memorySubmissionStore();
		const controller = new AgentChatSessionController({
			agentId: page.binding.agentId,
			interactionSessionId: intent.interactionSessionId,
			client,
			submissionStore: store,
		});
		controller.start();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().phase).toBe("ready"),
		);
		Object.assign(value, controller.getSnapshot());
		value.dequeueMessage = (id, restore) =>
			controller.dequeueMessage(id, restore);
		try {
			render(<ChatComposer session={value} disabled={false} />);
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.chat.queuedEdit") }),
			);
			await vi.waitFor(() => expect(canceled).toBe(true));
			// A completed native move retires the source composer's draft epoch.
			act(() =>
				useStore.setState({ chatDraftEpochs: { [page.binding.agentId]: 1 } }),
			);
			await act(async () => {
				release();
			});
			expect(page.queuedInputs.inputs).toEqual([]);
			expect(
				[...stored.values()].some(
					(input) => input.request.input === intent.input,
				),
				"the canceled input must remain recoverable after its source composer loses ownership",
			).toBe(true);
			expect(client.startTurn).not.toHaveBeenCalled();
		} finally {
			release();
			controller.stop();
			cleanup();
			useStore.setState({ chatDraftEpochs: {} });
		}
	});

    it("loads more queued inputs without submitting the current draft", async () => {
        const value = session("claude");
        value.queuedMessages = [{clientMessageId: "queue-1", sequence: 1, preview: "first"}];
        value.queuedMoreAfter = 64;
        value.loadMoreQueued = vi.fn(async () => {});
        render(<ChatComposer session={value} disabled={false} />);
        const composer = screen.getByRole("textbox");
        fireEvent.change(composer, {target: {value: "unsent draft"}});
        await act(async () => { fireEvent.click(screen.getByRole("button", {name: t("agents.chat.queuedMore")})); });
        expect(value.loadMoreQueued).toHaveBeenCalledOnce();
        expect(value.send).not.toHaveBeenCalled();
        expect((composer as HTMLTextAreaElement).value).toBe("unsent draft");
    });

	it("restores a failed steer to the composer without queueing another send", async () => {
		const value = session("codex");
		if (!value.page) throw new Error("expected page fixture");
		const page: AgentTimelinePageV1 = { ...value.page, liveText: [] };
		page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		const client = conversationClientFixture(() => page, {
			startTurn: vi.fn(async () => "accepted" as const),
			steerTurn: vi.fn(async () => {
				throw new Error("Delivery response lost");
			}),
		});
		const controller = new AgentChatSessionController({
			agentId: page.binding.agentId,
			interactionSessionId: page.binding.interactionSessionId,
			client,
		});
		controller.start();
		await act(async () => {});
		try {
			value.activeTurn = page.activeTurn;
			value.send = (input, restore) => controller.send(input, restore);
			render(<ChatComposer session={value} disabled={false} />);
			const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
			fireEvent.change(composer, { target: { value: "change direction" } });
			await act(async () => {
				fireEvent.keyDown(composer, { key: "Enter" });
			});
			expect(composer.value).toBe("change direction");
			expect(screen.getByText("Delivery response lost")).toBeTruthy();
			expect(controller.getSnapshot().queuedMessages).toEqual([]);
			expect(client.steerTurn).toHaveBeenCalledTimes(1);
			expect(client.startTurn).not.toHaveBeenCalled();
		} finally {
			controller.stop();
		}
	});

	it("keeps a queued message's wording between one turn's end and the next one's start", () => {
		// The backend ends a turn and starts the next queued one in two steps,
		// so a healthy Chat can read as having no turn between them (#3099).
		vi.useFakeTimers();
		try {
			const queued = [
				{ clientMessageId: "queue-1", sequence: 1, preview: "next" },
				{ clientMessageId: "queue-2", sequence: 2, preview: "after" },
			];
			const value = session("codex");
			value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
			value.queuedMessages = queued;
			const view = render(<ChatComposer session={value} disabled={false} />);
			expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();

			view.rerender(
				<ChatComposer
					session={{ ...value, activeTurn: undefined }}
					disabled={false}
				/>,
			);
			act(() => {
				vi.advanceTimersByTime(1_000);
			});
			expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();
			expect(
				screen.queryByText(t("agents.chat.queuedUntilRunning")),
			).toBeNull();

			view.rerender(
				<ChatComposer
					session={{
						...value,
						activeTurn: { turnId: "turn-2", clientMessageId: "queue-1" },
						queuedMessages: queued.slice(1),
					}}
					disabled={false}
				/>,
			);
			act(() => {
				vi.advanceTimersByTime(10_000);
			});
			expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();
		} finally {
			vi.useRealTimers();
		}
	});

	it("says a queued message waits for the session once no turn has run for a while", () => {
		// As while the backend keeps a provider it can't attach to yet (#3099).
		vi.useFakeTimers();
		try {
			const value = session("codex");
			value.activeTurn = undefined;
			value.queuedMessages = [
				{ clientMessageId: "queue-1", sequence: 1, preview: "next" },
			];
			render(<ChatComposer session={value} disabled={false} />);
			expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();

			act(() => {
				vi.advanceTimersByTime(5_000);
			});
			expect(
				screen.getByText(t("agents.chat.queuedUntilRunning")),
			).toBeTruthy();
			expect(screen.queryByText(t("agents.chat.queuedHint"))).toBeNull();
		} finally {
			vi.useRealTimers();
		}
	});

	it("sends Enter during an active turn, for the session to steer, and renders the queue", () => {
		const value = session("claude");
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		value.queuedMessages = [
			{
				clientMessageId: "queue-1",
				sequence: 1,
				preview: "ㅇㅇ 회수하고 있어?",
			},
		];
		render(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByText("ㅇㅇ 회수하고 있어?")).toBeTruthy();
		expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();

		const composer = screen.getByRole("textbox");
		fireEvent.change(composer, { target: { value: "다음 질문" } });
		fireEvent.keyDown(composer, { key: "Enter" });
		expect(value.send).toHaveBeenCalledWith("다음 질문", expect.any(Function));
		expect((composer as HTMLTextAreaElement).value).toBe("");
	});

	it("sends a follow-up without offering an interrupt where the provider has none", () => {
		const value = session("claude");
		if (!value.page) throw new Error("expected page fixture");
		value.page.stops = false;
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		value.queuedMessages = [
			{ clientMessageId: "queue-1", sequence: 1, preview: "Add tests" },
		];
		render(<ChatComposer session={value} disabled={false} />);
		expect(screen.queryByRole("button", { name: t("agents.chat.interrupt") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("agents.chat.queuedInterruptSend") })).toBeNull();
		fireEvent.change(screen.getByRole("textbox"), { target: { value: "Check the fix" } });
		fireEvent.click(screen.getByRole("button", { name: t("agents.chat.send") }));
		expect(value.send).toHaveBeenCalledWith("Check the fix", expect.any(Function));
		expect(value.interrupt).not.toHaveBeenCalled();
	});

	it("offers interrupt-and-send while a turn is active", () => {
		const value = session("claude");
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		value.queuedMessages = [
			{ clientMessageId: "queue-1", sequence: 1, preview: "보내줘" },
		];
		render(<ChatComposer session={value} disabled={false} />);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.chat.queuedInterruptSend"),
			}),
		);
		expect(value.interrupt).toHaveBeenCalledTimes(1);
	});

	it("hides interrupt-and-send once the turn has settled", () => {
		const value = session("claude");
		value.queuedMessages = [
			{ clientMessageId: "queue-1", sequence: 1, preview: "보내줘" },
		];
		render(<ChatComposer session={value} disabled={false} />);
		expect(
			screen.queryByRole("button", {
				name: t("agents.chat.queuedInterruptSend"),
			}),
		).toBeNull();
	});

	it("pulls a queued message back into the draft", async () => {
		const value = session("claude");
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		value.queuedMessages = [
			{ clientMessageId: "queue-1", sequence: 1, preview: "park me" },
		];
		value.dequeueMessage = vi.fn(async (_id, restore) => {
			restore?.("park me");
			return "park me";
		});
		render(<ChatComposer session={value} disabled={false} />);
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.chat.queuedEdit") }),
			);
		});
		expect(value.dequeueMessage).toHaveBeenCalledWith(
			"queue-1",
			expect.any(Function),
		);
		expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe(
			"park me",
		);
	});
});

describe("ChatComposer uncertain send recovery", () => {
	it("keeps unconfirmed input recoverable when its draft moves during restoration", async () => {
		const value = session("claude");
		const page = { ...value.page!, liveText: [] };
		const routeAuthority = testDureBackendRouteAuthority("backend", "one");
		const input: AgentChatSubmission = {
			agentId: page.binding.agentId,
			kind: "start",
			routeAuthority,
			request: {
				schemaVersion: 1,
				interactionSessionId: page.binding.interactionSessionId,
				runtime: page.binding.runtime,
				turnId: "unconfirmed-turn",
				clientMessageId: "unconfirmed-input",
				input: "original input",
				requestedAtMs: 10,
			},
		};
		const client = conversationClientFixture(() => page, {}, routeAuthority);
		let release!: () => void;
		const removing = new Promise<void>((resolve) => {
			release = resolve;
		});
		let removed = false;
		const controller = new AgentChatSessionController({
			agentId: input.agentId,
			interactionSessionId: input.request.interactionSessionId,
			client,
			submissionStore: {
				subscribe: () => () => {},
				list: async () => (removed ? [] : [input]),
				put: vi.fn(),
				remove: async () => {
					await removing;
					removed = true;
				},
			},
		});
		controller.start();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().phase).toBe("ready"),
		);
		value.actionError = controller.getSnapshot().actionError;
		value.retryTurnAvailable = controller.getSnapshot().retryTurnAvailable;
		value.editRetryableTurn = (restore) =>
			controller.editRetryableTurn(restore);
		try {
			render(<ChatComposer session={value} disabled={false} />);
			fireEvent.change(screen.getByRole("textbox"), {
				target: { value: "new draft" },
			});
			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.chat.editUncertainSend"),
				}),
			);
			const drafts = useStore.getState().chatDrafts[input.agentId];
			act(() =>
				useStore.getState().applyChatDraftMove({
					action: "begin",
					expected: drafts,
					packet: {
						drafts,
						transfer: {
							id: "recovery-move",
							digest: `sha256:${"0".repeat(64)}`,
							target: {
								identity: value.draftIdentity,
								sessionId: "runtime",
								projectId: "project",
								provider: "claude",
								worktreePath: "/repo",
								project: undefined,
							},
							source: {
								schemaVersion: 1,
								desktopId: "source",
								dockviewId: "dock-1",
								windowLabel: "main",
								windowGeneration: "boot-1",
								paneId: "agent:agent-1",
							},
							destination: {
								schemaVersion: 1,
								desktopId: "target",
								dockviewId: "dock-2",
								windowLabel: "peer",
								windowGeneration: "boot-2",
							},
						},
					},
				}),
			);
			await act(async () => {
				release();
			});
			const transferredText = Object.values(drafts ?? {})
				.map((draft) => draft.text)
				.join("\n");
			expect(
				transferredText.includes(input.request.input) || !removed,
				"the input must be in the transfer or remain in its durable recovery record",
			).toBe(true);
			expect(client.startTurn).not.toHaveBeenCalled();
		} finally {
			release();
			controller.stop();
			cleanup();
			useStore.setState({ chatDraftMoves: {}, chatDraftEpochs: {} });
		}
	});
	afterEach(() => cleanup());

	it("humanizes catalogued action errors and keeps the raw token visible", () => {
		const value = session("claude");
		value.actionError = "agent_conversation_provider_failed";
		render(<ChatComposer session={value} disabled={false} />);
		expect(
			screen.getByText(t("agents.chat.error.providerFailed")),
		).toBeTruthy();
		expect(screen.getByText("agent_conversation_provider_failed")).toBeTruthy();
	});

	it("dismisses a transient action error but never a parked retryable turn", () => {
		const value = session("claude");
		value.actionError = "agent_conversation_provider_failed";
		render(<ChatComposer session={value} disabled={false} />);
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(value.dismissActionError).toHaveBeenCalledTimes(1);
		cleanup();

		const parked = session("claude");
		parked.actionError = "agent_conversation_provider_failed";
		parked.retryTurnAvailable = true;
		render(<ChatComposer session={parked} disabled={false} />);
		expect(
			screen.queryByRole("button", { name: t("common.close") }),
		).toBeNull();
	});

	it("restores the uncertain input before a draft without losing either", async () => {
		const value = session("claude");
		value.actionError = "backend route changed";
		value.retryTurnAvailable = true;
		value.editRetryableTurn = vi.fn(async (restore) => restore("original input"));
		render(<ChatComposer session={value} disabled={false} />);
		const composer = screen.getByRole("textbox");
		fireEvent.change(composer, { target: { value: "new draft" } });

		fireEvent.keyDown(composer, { key: "Enter" });
		expect(value.send).not.toHaveBeenCalled();
		expect((composer as HTMLTextAreaElement).value).toBe("new draft");

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.chat.editUncertainSend"),
			}),
		);
		await act(async () => {});
		expect(value.editRetryableTurn).toHaveBeenCalledOnce();
		expect((composer as HTMLTextAreaElement).value).toBe(
			"original input\nnew draft",
		);
	});
});

function sessionLifecycleRow(
	sequence: number,
	state: "session_ready" | "session_exited",
	detail: string | null,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `lifecycle-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: sequence,
			body: { type: "lifecycle", state, detail },
		},
	};
}

/** A session view whose timeline ends with its provider's exit. */
function exitedSession(detail: string | null) {
	const value = session("claude");
	value.page!.rows = [
		...value.page!.rows,
		sessionLifecycleRow(2, "session_exited", detail),
	];
	value.page!.finalCursor = { epoch: "timeline-1", sequence: 2 };
	return value;
}

/** The composer over a real session controller, as the pane renders it. */
function ControlledComposer({
	controller,
	base,
	rows,
}: {
	controller: AgentChatSessionController;
	base: AgentChatSessionView;
	rows?: AgentTimelineRowV1[];
}) {
	const snapshot = useSyncExternalStore(
		controller.subscribe,
		controller.getSnapshot,
	);
	return (
		<ChatComposer
			disabled={false}
			session={{
				...base,
				...snapshot,
				...(rows && { page: { ...snapshot.page!, rows } }),
				send: (input, restore) => controller.send(input, restore),
				retryTurn: () => controller.retryTurn(),
				editRetryableTurn: (restore) => controller.editRetryableTurn(restore),
				resumeProvider: () => controller.resumeProvider(),
				dismissActionError: () => controller.dismissActionError(),
			}}
		/>
	);
}

describe("a refused Codex Cloud follow-up", () => {
	afterEach(() => {
		cleanup();
		useStore.setState({ chatDrafts: {} });
	});

	it.each([
		["cloud_sign_in", "work.cloud.signIn"],
		["usage_limit", "agents.chat.turnFailure.usageLimit"],
	] as const)("keeps the text and explains %s only until its own row arrives", async (providerCode, key) => {
		const language = currentLang();
		await ensureLangLoaded("ko");
		setLang("ko");
		onTestFinished(() => setLang(language));
		const base = session("codex");
		const page: AgentTimelinePageV1 = { ...base.page!, liveText: [], place: { kind: "cloud" } };
		const code = providerCode === "usage_limit" ? "cloud_usage_limit" : providerCode;
		const row = (clientMessageId: string, sequence: number): AgentTimelineRowV1 => {
			const entry = sessionLifecycleRow(sequence, "session_ready", null);
			entry.item.clientMessageId = clientMessageId;
			entry.item.body = { type: "error", code, message: "English fallback" };
			return entry;
		};
		page.rows = [row("earlier", 1)];
		let id = "";
		const client = conversationClientFixture(() => page, {
			deliverInput: async ({ clientMessageId }) => {
				id = clientMessageId;
				throw new DureBackendRequestError(
					"agent_conversation_provider_failed",
					`${providerCode}: English fallback`,
					{ kind: "operation", disposition: "terminal" },
					{ state: "failed", providerCode, clientMessageId },
				);
			},
		});
		const { store, stored } = memorySubmissionStore();
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client, submissionStore: store,
		});
		controller.start();
		onTestFinished(() => controller.stop());
		await vi.waitFor(() => expect(controller.getSnapshot().phase).toBe("ready"));
		const view = render(<ControlledComposer controller={controller} base={base} />);
		const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
		fireEvent.change(composer, { target: { value: "Run the tests again." } });
		await act(async () => fireEvent.keyDown(composer, { key: "Enter" }));
		const words = t(key, { name: "Codex Cloud", provider: "Codex" });
		expect.soft(view.container.textContent).toContain(words);
		expect.soft(view.container.textContent).not.toContain(providerCode);
		expect.soft(composer.value).toBe("Run the tests again.");
		expect.soft(stored.size).toBe(0);

		// The timeline may catch up after the refusal.
		view.rerender(
			<ControlledComposer controller={controller} base={base} rows={[...page.rows, row(id, 2)]} />,
		);
		expect(view.container.textContent).not.toContain(words);
		expect(view.container.textContent).not.toContain("English fallback");
		expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("Run the tests again.");
	});
});

describe("ChatComposer after its provider exited", () => {
	afterEach(() => {
		cleanup();
		useStore.setState({ chatDrafts: {} });
	});

	it.each([
		["antigravity", "thread-1", () => t("agents.restart.cloudProvider", { provider: "Antigravity" })],
		["codex", null, () => t("agents.restart.cloudNoThread")],
	] as const)("says why a %s cloud Chat can't go on, and leaves its draft to copy", async (provider, thread, text) => {
		const value = exitedSession(null);
		value.page!.place = { kind: "cloud" };
		value.page!.binding.providerId = provider;
		value.page!.binding.providerConversationRef = thread;
		useStore.getState().updateChatDraft(value.draftIdentity!, () => ({
			text: "still here",
			attachments: [],
		}));
		render(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByText(text())).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.chat.resumeSession") })).toBeNull();
		const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
		expect(composer.value).toBe("still here");
		expect(composer.disabled).toBe(false);
		expect(composer.readOnly).toBe(true);
		composer.select();
		expect(composer.value.slice(composer.selectionStart, composer.selectionEnd)).toBe("still here");
		await act(async () => {
			fireEvent.keyDown(composer, { key: "Enter" });
		});
		expect(value.send).not.toHaveBeenCalled();
	});

	it("says the session ended and sends what is typed, for the backend to start it", async () => {
		const value = exitedSession('{"code":143,"signal":null}');
		render(<ChatComposer session={value} disabled={false} />);
		const ended = screen.getByText(t("sessions.recovery.ended"));
		expect(screen.getByText("exit 143")).toBeTruthy();
		const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
		// The notice heads the composer's own box, above the input.
		const strip = ended.closest("[data-slot=alert]")!;
		expect(strip.parentElement!.contains(composer)).toBe(true);
		expect(composer.disabled).toBe(false);
		fireEvent.change(composer, { target: { value: "still here" } });
		await act(async () => {
			fireEvent.keyDown(composer, { key: "Enter" });
		});
		expect(value.send).toHaveBeenCalledWith("still here", expect.anything());
		expect(composer.value).toBe("");
		// Resume stays, for a start with nothing sent.
		expect(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		).toBeTruthy();
	});

	it("keeps the draft and says it waits for a Resume once the backend refused to start the session for it", async () => {
		const value = exitedSession('{"code":143,"signal":null}');
		value.send = vi.fn(async (input, restore) => {
			const refused = new DureBackendRequestError(
				"agent_conversation_runtime_unavailable",
				"agent_conversation_runtime_unavailable",
				{ kind: "operation", disposition: "terminal" },
			);
			value.inputRefusedFor = value.page?.binding.runtime;
			restore?.(input, refused);
			throw refused;
		});
		render(<ChatComposer session={value} disabled={false} />);
		const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
		fireEvent.change(composer, { target: { value: "still here" } });
		await act(async () => {
			fireEvent.keyDown(composer, { key: "Enter" });
		});
		expect(composer.value).toBe("still here");
		// One notice says it, with Resume: no second alert.
		expect(screen.getByText(t("agents.chat.providerExited"))).toBeTruthy();
		expect(screen.queryByText(t("sessions.recovery.ended"))).toBeNull();
		expect(
			screen.queryByText(t("agents.chat.error.runtimeUnavailable")),
		).toBeNull();
		expect(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		).toBeTruthy();
	});

	it("shows a start for a sent message as a running Resume, until the message leaves the queue or waits on a person", () => {
		const value = exitedSession('{"code":143,"signal":null}');
		value.startingForInput = true;
		value.queuedMessages = [
			{ clientMessageId: "message-1", sequence: 1, preview: "still here" },
		];
		const { rerender } = render(<ChatComposer session={value} disabled={false} />);
		const resuming = screen.getByRole("button", {
			name: t("agents.chat.resumingSession"),
		}) as HTMLButtonElement;
		expect(resuming.disabled).toBe(true);
		fireEvent.click(resuming);
		expect(value.resumeProvider).not.toHaveBeenCalled();

		const resumable = () => {
			const button = screen.getByRole("button", {
				name: t("agents.chat.resumeSession"),
			}) as HTMLButtonElement;
			expect(button.disabled).toBe(false);
		};
		rerender(
			<ChatComposer
				session={{
					...value,
					runtimeWait: { kind: "resume", attentionId: "wait:resume:message-1" },
				}}
				disabled={false}
			/>,
		);
		resumable();
		rerender(
			<ChatComposer session={{ ...value, queuedMessages: [] }} disabled={false} />,
		);
		resumable();
	});

	it("says a clean exit ended the session without a reason", () => {
		const value = exitedSession('{"code":0,"signal":null}');
		const { container } = render(<ChatComposer session={value} disabled={false} />);
		expect(screen.getByText(t("sessions.recovery.ended"))).toBeTruthy();
		expect(container.querySelector("[data-slot=alert] code")).toBeNull();
	});

	it("shows a running Resume, one that did not restart and one the backend refused", () => {
		const value = exitedSession('{"code":143,"signal":null}');
		value.providerResume = { exitItemId: "lifecycle-2", state: "resuming" };
		const { rerender } = render(<ChatComposer session={value} disabled={false} />);
		const pending = screen.getByRole("button", {
			name: t("agents.chat.resumingSession"),
		}) as HTMLButtonElement;
		expect(pending.disabled).toBe(true);

		value.providerResume = { exitItemId: "lifecycle-2", state: "not_restarted" };
		rerender(<ChatComposer session={{ ...value }} disabled={false} />);
		expect(screen.getByText(t("agents.chat.resumeNotRestarted"))).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		);
		expect(value.resumeProvider).toHaveBeenCalledOnce();

		value.providerResume = {
			exitItemId: "lifecycle-2",
			state: "failed",
			refusal: {
				code: "agent_conversation_provider_failed",
				message: "launch_failed: Claude needs to sign in again",
			},
		};
		rerender(<ChatComposer session={{ ...value }} disabled={false} />);
		expect(
			screen.getByText(
				t("agents.chat.resumeFailed", {
					reason: "launch_failed: Claude needs to sign in again",
				}),
			),
		).toBeTruthy();
		expect(screen.getByText("agent_conversation_provider_failed")).toBeTruthy();
	});

	it("says why a queued prompt that waits on a Resume or its own login ended the session, until a reading without the wait (#3475)", async () => {
		const value = {
			...session("claude"),
			runtimeWait: { kind: "resume", attentionId: "wait:resume:message-1" },
		};
		const { rerender } = render(
			<ChatComposer session={value} disabled={false} />,
		);
		expect(screen.getByText(t("sessions.recovery.ended"))).toBeTruthy();
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.startCause")),
		).toBeTruthy();
		// Another message joins the queue behind the one that waits.
		const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
		fireEvent.change(composer, { target: { value: "and this" } });
		await act(async () => {
			fireEvent.keyDown(composer, { key: "Enter" });
		});
		expect(value.send).toHaveBeenCalledWith("and this", expect.anything());
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		);
		expect(value.resumeProvider).toHaveBeenCalledOnce();

		const login = {
			kind: "login",
			code: "codex_app_server_credential_unavailable",
			attentionId: "wait:codex_app_server_credential_unavailable:message-1",
		};
		rerender(
			<ChatComposer
				session={{ ...value, runtimeWait: login }}
				disabled={false}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.resumeFailed", {
					reason: t("agents.runtime.keptLogin.signedOut"),
				}),
			),
		).toBeTruthy();
		expect(
			screen.queryByText(t("agents.chat.runtimeRepair.startCause")),
		).toBeNull();
		expect(document.body.textContent).not.toContain(login.code);

		// A person's fix heads the strip, with the Resume that starts it after.
		rerender(
			<ChatComposer
				session={{
					...value,
					runtimeWait: { kind: "person", attentionId: "wait:person:message-1" },
				}}
				disabled={false}
			/>,
		);
		expect(screen.getByText(t("agents.chat.waitsForFix"))).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		).toBeTruthy();

		// A kind this app doesn't know shows nothing new, and the next reading
		// has no wait.
		for (const runtimeWait of [
			{ kind: "future_kind", attentionId: "wait:future:message-1" },
			undefined,
		]) {
			rerender(
				<ChatComposer session={{ ...value, runtimeWait }} disabled={false} />,
			);
			expect(screen.queryByText(t("sessions.recovery.ended"))).toBeNull();
			expect(
				screen.queryByRole("button", { name: t("agents.chat.resumeSession") }),
			).toBeNull();
		}
	});

	it("still runs Dure's own commands", async () => {
		const value = exitedSession('{"code":143,"signal":null}');
		const onNewConversation = vi.fn();
		render(
			<ChatComposer
				session={value}
				disabled={false}
				onNewConversation={onNewConversation}
			/>,
		);
		const composer = screen.getByRole("textbox");
		fireEvent.change(composer, { target: { value: "/clear" } });
		await act(async () => {
			fireEvent.keyDown(composer, { key: "Enter" });
		});
		expect(onNewConversation).toHaveBeenCalledOnce();
		expect(value.send).not.toHaveBeenCalled();
	});

	it("returns an unconfirmed send to the draft by itself", async () => {
		const value = exitedSession('{"code":143,"signal":null}');
		value.retryTurnAvailable = true;
		value.actionError = t("ipc.agentConversation.deliveryUnconfirmed");
		value.editRetryableTurn = vi.fn(async (restore) => restore("original input"));
		render(<ChatComposer session={value} disabled={false} />);
		await act(async () => {});
		expect(value.editRetryableTurn).toHaveBeenCalledOnce();
		expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe(
			"original input",
		);
		expect(value.retryTurn).not.toHaveBeenCalled();
		// This session view keeps the turn parked, as a failed return would:
		// the person can return it again, or ask the backend for it again.
		expect(
			screen.getByRole("button", { name: t("agents.chat.retrySend") }),
		).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.chat.editUncertainSend") }),
		).toBeTruthy();
	});

	it("keeps a message sent just before the exit was known as the draft (#807)", async () => {
		const routeAuthority = testDureBackendRouteAuthority("backend", "one");
		const base = session("claude");
		const page: AgentTimelinePageV1 = {
			...base.page!,
			liveText: [],
			rows: [sessionLifecycleRow(1, "session_ready", null)],
			finalCursor: { epoch: "timeline-1", sequence: 1 },
		};
		let invalidate: (event: AgentConversationInvalidationV1) => void = () => {};
		const client = conversationClientFixture(() => page, {
			read: async (request) => ({
				backend: routeAuthority.backend,
				routeAuthority,
				read: {
					type: "page",
					page: {
						...page,
						rows: page.rows.filter(
							(row) => row.cursor.sequence > (request.cursor?.sequence ?? 0),
						),
					},
				},
			}),
			subscribe: async (_request, onInvalidation) => {
				invalidate = onInvalidation;
				return {
					backend: routeAuthority.backend,
					routeAuthority,
					initial: { type: "page", page },
					subscriptionId: "test",
					close: async () => {},
				};
			},
			// The provider process is gone; the host refuses the turn.
			startTurn: vi.fn(async () => {
				throw new DureBackendRequestError(
					"agent_conversation_provider_failed",
					"remote_query_exited",
					{ kind: "operation", disposition: "terminal" },
				);
			}),
		});
		const { store, stored } = memorySubmissionStore();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client,
			submissionStore: store,
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			render(<ControlledComposer controller={controller} base={base} />);
			const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
			fireEvent.change(composer, { target: { value: "hello" } });
			await act(async () => {
				fireEvent.keyDown(composer, { key: "Enter" });
			});
			await vi.waitFor(() =>
				expect(controller.getSnapshot().retryTurnAvailable).toBe(true),
			);
			expect(composer.value).toBe("");

			// The exit row lands on the timeline the conversation shows.
			page.rows = [
				...page.rows,
				sessionLifecycleRow(2, "session_exited", '{"code":143,"signal":null}'),
			];
			page.finalCursor = { epoch: "timeline-1", sequence: 2 };
			await act(async () => {
				invalidate({
					kind: "changed",
					interactionSessionId: "interaction-1",
					timelineCursor: page.finalCursor,
					kinds: ["timeline"],
				});
			});
			await vi.waitFor(() => expect(composer.value).toBe("hello"));
			await vi.waitFor(() =>
				expect(controller.getSnapshot().retryTurnAvailable).toBe(false),
			);
			expect(stored.size).toBe(0);
			expect(screen.getByText(t("sessions.recovery.ended"))).toBeTruthy();
			expect(
				screen.queryByText(t("ipc.agentConversation.deliveryUnconfirmed")),
			).toBeNull();
			expect(
				screen.queryByRole("button", { name: t("agents.chat.retrySend") }),
			).toBeNull();
			// Sent again, it goes to the backend, which starts the session for it.
			vi.mocked(client.startTurn).mockResolvedValueOnce("accepted");
			await act(async () => {
				fireEvent.keyDown(composer, { key: "Enter" });
			});
			expect(client.startTurn).toHaveBeenCalledTimes(2);
			expect(composer.value).toBe("");
		} finally {
			controller.stop();
		}
	});

	it.each([
		["records the relaunched session's start", true],
		["is older and records it only at the first input", false],
	])(
		"resumes the session and sends the kept draft to the relaunched provider when the backend %s (#807)",
		async (_name, recordsStart) => {
			const routeAuthority = testDureBackendRouteAuthority("backend", "one");
			const base = session("claude");
			let page: AgentTimelinePageV1 = {
				...base.page!,
				liveText: [],
				rows: [
					sessionLifecycleRow(1, "session_ready", null),
					sessionLifecycleRow(2, "session_exited", '{"code":143,"signal":null}'),
				],
				finalCursor: { epoch: "timeline-1", sequence: 2 },
			};
			const relaunched = {
				...page.binding,
				runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
				bindingRevision: 2,
			};
			const client = conversationClientFixture(() => page, {
				// The backend relaunches Claude. A current one has recorded the
				// bound Query's start before recover answers.
				recover: vi.fn(async () => {
					page = {
						...page,
						binding: relaunched,
						...(recordsStart && {
							rows: [...page.rows, sessionLifecycleRow(3, "session_ready", null)],
							finalCursor: { epoch: "timeline-1", sequence: 3 },
						}),
					};
					return relaunched;
				}),
				read: async () => ({
					backend: routeAuthority.backend,
					routeAuthority,
					read: { type: "page", page: { ...page, rows: [] } },
				}),
				startTurn: vi.fn(async () => "accepted" as const),
			});
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client,
				submissionStore: memorySubmissionStore().store,
			});
			controller.start();
			try {
				await vi.waitFor(() =>
					expect(controller.getSnapshot().phase).toBe("ready"),
				);
				render(<ControlledComposer controller={controller} base={base} />);
				const composer = screen.getByRole("textbox") as HTMLTextAreaElement;
				fireEvent.change(composer, { target: { value: "hello" } });
				const ended = t("sessions.recovery.ended");
				expect(screen.getByText(ended)).toBeTruthy();

				await act(async () => {
					fireEvent.click(
						screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
					);
				});
				await vi.waitFor(() => expect(screen.queryByText(ended)).toBeNull());
				expect(client.recover).toHaveBeenCalledOnce();
				expect(composer.value).toBe("hello");

				await act(async () => {
					fireEvent.keyDown(composer, { key: "Enter" });
				});
				expect(client.startTurn).toHaveBeenCalledOnce();
				expect(vi.mocked(client.startTurn).mock.calls[0]![0]).toMatchObject({
					runtime: relaunched.runtime,
					input: "hello",
				});
			} finally {
				controller.stop();
			}
		},
	);
});

describe("ChatComposer while a runtime change did not start the session", () => {
	afterEach(() => {
		cleanup();
		useStore.setState({ chatDrafts: {} });
	});
	const details =
		"change: account\nfailure: credential_unavailable (codex_app_server_credential_unavailable)\noperation: switch-1";
	const repairView = (
		patch: Partial<ChatRuntimeRepairView> = {},
	): ChatRuntimeRepairView => ({
		change: "account",
		cause: "sign_in",
		check: null,
		account: null,
		previousAccount: null,
		steps: ["resume"],
		resuming: false,
		resumeFailed: false,
		resumeReason: null,
		details,
		run: vi.fn(),
		...patch,
	});

	it.each([null, "restart", "settings"] as const)(
		"shows the last failed restart beside a single Resume (change %s)",
		(change) => {
			const reason = "thread/resume refused attempt 2";
			const value = exitedSession(
				JSON.stringify({ reason: `managed_provider_launch_failed: codex: ${reason}` }),
			);
			render(
				<ChatComposer
					session={value}
					disabled={false}
					runtimeRepair={
						change ? repairView({ change, cause: "start" }) : undefined
					}
				/>,
			);
			const said = t("agents.chat.restartRefused", { provider: "Codex", reason });
			const words =
				change === "settings"
					? `${said} ${t("agents.chat.runtimeRepair.restores")}`
					: said;
			expect(screen.getByText(words)).toBeTruthy();
			if (change) {
				expect(screen.queryByText(/managed_provider_launch_failed/)).toBeNull();
			} else {
				const code = screen.getByText(`managed_provider_launch_failed: codex: ${reason}`);
				expect(code.matches("[data-selectable] code")).toBe(true);
			}
			const resume = screen.getByRole("button", {
				name: t("agents.chat.resumeSession"),
			}) as HTMLButtonElement;
			expect(resume.disabled).toBe(false);
		},
	);

	it.each([
		["en", "Release notes is using this conversation. This agent continues once Release notes stops."],
		["ko", "에이전트 Release notes에서 이 대화를 사용하고 있습니다. 해당 에이전트가 멈추면 이 에이전트가 이어서 시작합니다."],
	] as const)("opens the Agent holding the conversation and keeps its session ID in details (%s)", async (lang, title) => {
		const language = currentLang();
		onTestFinished(() => setLang(language));
		await ensureLangLoaded(lang);
		setLang(lang);
		const openHolder = vi.fn();
		render(
			<ChatComposer
				session={exitedSession('{"code":143,"signal":null}')}
				disabled={false}
				runtimeRepair={repairView({
					change: null,
					cause: null,
					steps: [],
					conversationHolderSessionId: "session-held",
					conversationHolder: { agentId: "agent-2", name: "Release notes" },
					openHolder,
					details: "session: session-held\noperation: wake-1",
				})}
			/>,
		);
		expect(screen.getByText(title)).toBeTruthy();
		expect(screen.queryByText(/session-held/)).toBeNull();
		expect(screen.queryByRole("button", { name: t("agents.chat.resumeSession") })).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("work.recoveryRisk.openAgent", { name: "Release notes" }) }));
		expect(openHolder).toHaveBeenCalledExactlyOnceWith("agent-2");
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText(/session-held/)).toBeTruthy();
	});

	it("names the change in words, offers its Resume in place of the exit's, keeps codes behind details, and says queued messages wait for the session", () => {
		const value = exitedSession('{"code":143,"signal":null}');
		value.queuedMessages = [
			{ clientMessageId: "queue-1", sequence: 1, preview: "continue" },
		];
		const runtimeRepair = repairView();
		const { rerender } = render(
			<ChatComposer
				session={value}
				disabled={false}
				runtimeRepair={runtimeRepair}
			/>,
		);
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.account")),
		).toBeTruthy();
		expect(
			screen.getByText(
				`${t("agents.chat.runtimeRepair.signInCause")} ${t("agents.chat.runtimeRepair.restores")}`,
			),
		).toBeTruthy();
		expect(screen.queryByText(/codex_app_server_credential_unavailable/)).toBeNull();
		expect(screen.queryByText(t("sessions.recovery.ended"))).toBeNull();
		expect(screen.getByText(t("agents.chat.queuedUntilRunning"))).toBeTruthy();
		expect(screen.queryByText(t("agents.chat.queuedHint"))).toBeNull();

		fireEvent.click(
			screen.getByRole("button", { name: t("common.viewErrorDetails") }),
		);
		expect(screen.getByText(/codex_app_server_credential_unavailable/)).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.resumeSession") }),
		);
		expect(runtimeRepair.run).toHaveBeenCalledWith("resume");
		expect(value.resumeProvider).not.toHaveBeenCalled();

		rerender(<ChatComposer session={value} disabled={false} />);
		expect(
			screen.queryByText(t("agents.chat.runtimeRepair.account")),
		).toBeNull();
		expect(screen.getByText(t("sessions.recovery.ended"))).toBeTruthy();
		// No turn runs for them to follow (#3099).
		expect(screen.getByText(t("agents.chat.queuedUntilRunning"))).toBeTruthy();
		expect(screen.queryByText(t("agents.chat.queuedHint"))).toBeNull();
	});

	it("says what to fix in the account's folder when its login failed a check there (#2662)", () => {
		render(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({
					check: "credential_overlay_wrong_type",
					account: "Work",
					previousAccount: "Home",
				})}
			/>,
		);
		// The account, the fix ending in switching again, and the account
		// Resume restarts it on.
		const check = t("agents.chat.runtimeRepair.checkCauseNamed", {
			account: "Work",
			check: t("agents.parkedCheck.switch.ownEntries"),
		});
		expect(
			screen.getByText(
				`${check} ${t("agents.chat.runtimeRepair.restoresOn", { account: "Home" })}`,
			),
		).toBeTruthy();
		// The change's sentence keeps the strip's width: the smallest box that
		// holds the words and the controls doesn't hold it.
		const resume = screen.getByRole("button", {
			name: t("agents.chat.resumeSession"),
		});
		let row = screen.getByText(check, { exact: false });
		while (!row.contains(resume)) row = row.parentElement!;
		expect(
			row.contains(screen.getByText(t("agents.chat.runtimeRepair.account"))),
		).toBe(false);
		expect(
			screen.queryByText(t("agents.chat.runtimeRepair.signInCause"), {
				exact: false,
			}),
		).toBeNull();
	});

	it("keeps the check's words once a Resume failed on the same check (#2662)", () => {
		render(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({
					change: "restart",
					check: "credential_overlay_unwritable",
					resumeFailed: true,
				})}
			/>,
		);
		// Not a switch: the fix ends in resuming it.
		const check = t("agents.chat.runtimeRepair.checkCause", {
			check: t("agents.parkedCheck.resume.unwritable"),
		});
		expect(
			screen.getByText(
				`${check} ${t("agents.chat.runtimeRepair.resumeFailed")}`,
			),
		).toBeTruthy();
	});

	it("says to try again for a change it can't name, which may be a switch whose Resume goes back (#2662)", () => {
		render(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({
					change: null,
					check: "credential_overlay_unwritable",
					account: "Work",
				})}
			/>,
		);
		const check = t("agents.chat.runtimeRepair.checkCauseNamed", {
			account: "Work",
			check: t("agents.accountCheck.unwritable"),
		});
		expect(screen.getByText(check, { exact: false })).toBeTruthy();
	});

	it("offers signing in again or another account, not Resume, when the session's own sign-in failed", () => {
		const runtimeRepair = repairView({
			change: "restart",
			steps: ["sign_in", "choose_account"],
		});
		render(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={runtimeRepair}
			/>,
		);
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.restart")),
		).toBeTruthy();
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.signInCause")),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.resumeSession") }),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.recovery.signIn") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.chat.runtimeRepair.chooseAccount"),
			}),
		);
		expect(
			(runtimeRepair.run as ReturnType<typeof vi.fn>).mock.calls,
		).toEqual([["sign_in"], ["choose_account"]]);
	});

	it("waits on a running Resume and says when one did not restart the session", () => {
		const { rerender } = render(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({ resuming: true })}
			/>,
		);
		const pending = screen.getByRole("button", {
			name: t("agents.chat.resumingSession"),
		}) as HTMLButtonElement;
		expect(pending.disabled).toBe(true);

		rerender(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({ cause: null, resumeFailed: true })}
			/>,
		);
		// The change's own cause gives way to the Resume's.
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.resumeFailed")),
		).toBeTruthy();
		expect(
			screen.queryByText(t("agents.chat.runtimeRepair.signInCause")),
		).toBeNull();
		rerender(
			<ChatComposer
				session={session("codex")}
				disabled={false}
				runtimeRepair={repairView({
					cause: null,
					resumeFailed: true,
					resumeReason: "The backend did not answer.",
				})}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.resumeFailed", {
					reason: "The backend did not answer.",
				}),
			),
		).toBeTruthy();
		expect(
			(
				screen.getByRole("button", {
					name: t("agents.chat.resumeSession"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(false);
	});

	it("says which change when it is not known yet, and offers nothing while the composer is locked", () => {
		render(
			<ChatComposer
				session={session("codex")}
				disabled
				runtimeRepair={repairView({ change: null, cause: null })}
			/>,
		);
		expect(
			screen.getByText(t("agents.chat.runtimeRepair.unknown")),
		).toBeTruthy();
		expect(
			(
				screen.getByRole("button", {
					name: t("agents.chat.resumeSession"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
	});
});

function Follower({ value }: { value: AgentChatSessionView }) {
	const { launchSelection } = useChatLaunchSelectionOwner(value, {
		agentId: value.draftIdentity.agentId,
		launch: mocks.launch,
		busy: false,
	});
	return (
		<ChatComposer
			session={value}
			disabled={false}
			launchSelection={launchSelection}
			attachmentTarget={onDevbox}
		/>
	);
}

describe("ChatComposer launch-selection controls", () => {
	afterEach(() => {
		cleanup();
		mocks.launch.switchSelection.mockClear();
		mocks.launch.dismissError.mockClear();
		mocks.launch.model = "gpt-5.6-sol";
		mocks.launch.effort = "xhigh";
		mocks.launch.permissionMode = "default";
		mocks.launch.loaded = true;
		mocks.launch.hydrationError = false;
		mocks.launch.error = null;
	});

	it("holds the picks a turn holds while its files upload, and every pick where it follows the pane (#2718)", async () => {
		const { uploadSshFilesToTempDirectory: upload } = await import("@/lib/ipc");
		const hosts = useStore.getState().sshHosts;
		useStore.setState({ sshHosts: [{ ...devboxHost }] });
		onTestFinished(() => {
			useStore.setState({ sshHosts: hosts });
		});
		const base = session("codex");
		const page = base.page!;
		const reported = {
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "turn-settings",
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				createdAtMs: 2,
				body: {
					type: "provider_evidence" as const,
					namespace: "provider.codex",
					kind: "turn_settings",
					value: { phase: "ran", model: "gpt-5.6-sol", effort: "xhigh" },
				},
			},
		};
		const value = { ...base, page: { ...page, rows: [...page.rows, reported] } };
		const locked = (label: string) => {
			if (launchPill().hasAttribute("disabled")) return true;
			const disabled = launchRow(t(label)).hasAttribute("data-disabled");
			closeLaunchMenu();
			return disabled;
		};
		const sendWithFiles = async () => {
			let finish!: (paths: string[]) => void;
			vi.mocked(upload).mockImplementationOnce(
				() => new Promise<string[]>((resolve) => { finish = resolve; }),
			);
			fireEvent.paste(screen.getByRole("textbox"), pastedPicture());
			await screen.findByText("image.png");
			fireEvent.change(screen.getByRole("textbox"), { target: { value: "look" } });
			fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
			await screen.findByRole("status");
			return async () => {
				await act(async () => {
					finish(["/tmp/dure-drop-1/image.png"]);
				});
				await vi.waitFor(() => expect(screen.queryByRole("status")).toBeNull());
			};
		};

		// The pane's own composer: its Codex Chat takes a model or effort from
		// its next turn, and holds the permissions, which restart it.
		render(
			<PaneChatComposer
				session={value}
				disabled={false}
				launch={mocks.launch}
				attachmentTarget={onDevbox}
			/>,
		);
		expect(locked("agents.chat.permissionLabel")).toBe(false);
		let sent = await sendWithFiles();
		expect(locked("work.launch.effortLabel")).toBe(false);
		expect(locked("agents.chat.permissionLabel")).toBe(true);
		await sent();
		expect(locked("agents.chat.permissionLabel")).toBe(false);
		cleanup();

		// A composer that follows the pane, which doesn't see its send, holds
		// every pick until it is sent.
		render(<Follower value={value} />);
		sent = await sendWithFiles();
		expect(locked("work.launch.effortLabel")).toBe(true);
		await sent();
		expect(locked("work.launch.effortLabel")).toBe(false);
	});

	it("dismisses a failed launch-selection action without another runtime mutation", () => {
		mocks.launch.error = "Chat is unavailable";
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);

		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));

		expect(mocks.launch.dismissError).toHaveBeenCalledOnce();
		expect(mocks.launch.switchSelection).not.toHaveBeenCalled();
	});

	it("keeps context usage beyond the newest 128 rows until the conversation or evidence changes", () => {
		const value = session("codex");
		const page = value.page!;
		const row = (sequence: number, kind: string, evidence: unknown): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: { ...page.rows[0]!.item, itemId: String(sequence), body: {
				type: "provider_evidence", namespace: "provider.codex", kind, value: evidence,
			} },
		});
		const model = (name: string) => ({ model: name, phase: "ran" });
		const usage = row(2, "context_usage", { usedTokens: 1, capacityTokens: 2 });
		const tail = Array.from({ length: 128 }, (_, index) => row(index + 3, "prompt_state", {}));
		const pane = (rows: AgentTimelineRowV1[], timelineEpoch = "timeline-1", replacing = false) =>
			<ChatComposer disabled={false} replacing={replacing} session={{ ...value, page: { ...page, rows,
				binding: { ...page.binding, timelineEpoch },
				finalCursor: rows[rows.length - 1]?.cursor ?? { epoch: timelineEpoch, sequence: 0 },
			} }} />;
		const view = render(pane(tail));
		const ring = () => view.container.querySelector('[data-slot="chat-context"]');
		expect(ring()).toBeNull();
		for (const boundary of [
			row(134, "conversation_summary", {}),
			row(134, "turn_settings", model("luna")),
			row(134, "context_usage", {}),
			null,
		]) {
			view.rerender(pane([row(1, "turn_settings", model("sol")), usage]));
			expect(ring()).not.toBeNull();
			// Beside Send, an arc that moves would read as work in progress.
			expect(ring()!.querySelector('[data-slot="usage-meter-ring-value"]')!.getAttribute("class")).not.toContain("transition");
			view.rerender(pane([usage, ...tail.slice(0, 127)]));
			view.rerender(pane(tail));
			expect(ring()).not.toBeNull();
			view.rerender(pane([sessionLifecycleRow(131, "session_exited", null)], "timeline-1", true));
			view.rerender(pane([sessionLifecycleRow(132, "session_ready", null)]));
			expect(ring()).not.toBeNull();
			view.rerender(pane([row(133, "turn_settings", model("sol"))]));
			expect(ring()).not.toBeNull();
			view.rerender(boundary ? pane([boundary]) : pane([], "timeline-2"));
			expect(ring()).toBeNull();
			view.rerender(pane(tail));
			expect(ring()).toBeNull();
		}
	});

	it("keeps context usage when the installed CLI resolves the model menu differently", async () => {
		const value = session("claude");
		const page = value.page!;
		const model = (resolvedModel: string, displayName: string) => ({
			value: "opus", resolvedModel, displayName, supportsEffort: false, supportedEffortLevels: [],
		});
		const pinned = "claude-opus-5-5[1m]";
		const first = page.rows[0]!;
		const row = (sequence: number, kind: string, evidence: unknown): AgentTimelineRowV1 => ({
			cursor: { ...first.cursor, sequence },
			item: { ...first.item, itemId: kind, body: {
				type: "provider_evidence", namespace: "provider.claude", kind, value: evidence,
			} },
		});
		page.rows = [
			row(1, "provider_catalog", { models: [model(pinned, "Pinned Opus")] }),
			row(2, "context_usage", { usedTokens: 1, capacityTokens: 2, model: pinned }),
		];
		page.finalCursor = page.rows[1]!.cursor;
		const load = async () => ({ models: [model("claude-opus-5-6", "Installed Opus")] });
		const view = render(<PaneChatComposer session={value} disabled={false}
			launch={{ ...mocks.launch, model: "opus" }} catalogSource={{ key: "local", load }} />);
		const ring = () => view.container.querySelector('[data-slot="chat-context"]');
		expect(ring()).not.toBeNull();
		openLaunchRow(t("agents.chat.modelLabel"));
		await screen.findByRole("menuitemradio", { name: "Installed Opus" });
		expect(ring()).not.toBeNull();
	});

	it("keeps context usage for a Claude alias after the catalog leaves the page", () => {
		const value = session("claude");
		const page = value.page!;
		const row = (kind: string, evidence: unknown): AgentTimelineRowV1 => ({
			...page.rows[0]!, item: { ...page.rows[0]!.item, itemId: kind, body: {
				type: "provider_evidence", namespace: "provider.claude", kind, value: evidence,
			} },
		});
		const usage = row("context_usage", { usedTokens: 1, capacityTokens: 2, model: "claude-opus-5-5[1m]" });
		const pane = (model: string, rows = [usage]) =>
			<PaneChatComposer disabled={false} launch={{ ...mocks.launch, model }}
				session={{ ...value, page: { ...page, rows } }} />;
		const view = render(pane("opus"));
		const ring = () => view.container.querySelector('[data-slot="chat-context"]');
		expect(ring()).not.toBeNull();
		view.rerender(pane("claude-haiku-5"));
		expect(ring()).toBeNull();
		const catalog = row("provider_catalog", { models: [
			{ value: "opus", resolvedModel: "claude-opus-5-5[1m]", displayName: "Opus" },
			{ value: "haiku", resolvedModel: "claude-haiku-5", displayName: "Haiku" },
		] });
		view.rerender(pane("haiku", [catalog, usage]));
		expect(ring()).toBeNull();
		view.rerender(pane("opus", [catalog, usage]));
		expect(ring()).not.toBeNull();
		view.rerender(pane("opus"));
		expect(ring()).not.toBeNull();
		view.rerender(pane("haiku"));
		expect(ring()).toBeNull();
		view.rerender(pane("haiku", [row("provider_catalog", { models: [] }), usage]));
		expect(ring()).not.toBeNull();
	});

	it("keeps context usage on its own Chat when two agents share one account", async () => {
		const language = currentLang();
		onTestFinished(() => setLang(language));
		await ensureLangLoaded("en");
		setLang("en");
		const chat = (id: string, usedTokens: number) => {
			const value = session("codex");
			const page = value.page!;
			const identity = { agentId: id, interactionSessionId: `chat-${id}` };
			Object.assign(page.binding, identity);
			const catalog = page.rows[0]!;
			page.rows.push({
				cursor: { ...catalog.cursor, sequence: 2 },
				item: { ...catalog.item, itemId: "usage", body: {
					type: "provider_evidence", namespace: "provider.codex", kind: "context_usage",
					value: { usedTokens, capacityTokens: 200_000, model: mocks.launch.model },
				} },
			});
			return { ...value, draftIdentity: { ...value.draftIdentity, ...identity } };
		};
		const first = chat("a", 124_000);
		const second = chat("b", 170_000);
		const pane = (value: AgentChatSessionView) =>
			<PaneChatComposer session={value} launch={{ ...mocks.launch }} disabled={false} />;
		const view = render(pane(first));
		const ring = () => screen.queryByRole("img", { name: /^Context:/ });
		expect(ring()?.getAttribute("aria-label")).toBe("Context: 62% used. 124k of 200k tokens in this conversation");
		expect(ring()?.closest("button")).toBeNull();
		view.rerender(pane({ ...second, page: first.page }));
		expect(ring()).toBeNull();
		view.rerender(pane(second));
		expect(ring()?.getAttribute("aria-label")).toContain("85%");
		mocks.launch.model = "gpt-5.6-luna";
		view.rerender(pane(second));
		expect(ring()).toBeNull();
	});

	it("shows the committed model and effort as picker values", () => {
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		expect(launchPill().textContent).toBe(`GPT-5.6 Sol ${t("work.launch.effort.xhigh")}`);
	});

	it("keeps a Codex Chat's pills through a turn and a pick its runtime takes from its next turn", () => {
		const base = session("codex");
		const page = base.page!;
		const reported = {
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "turn-settings",
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				createdAtMs: 2,
				body: {
					type: "provider_evidence" as const,
					namespace: "provider.codex",
					kind: "turn_settings",
					value: { phase: "ran", model: "gpt-5.6-sol", effort: "high" },
				},
			},
		};
		const running = (rows: typeof page.rows, runtime = page.binding.runtime) => ({
			...base,
			page: { ...page, rows, binding: { ...page.binding, runtime } },
			activeTurn: { turnId: "turn-1", clientMessageId: "message-1" },
		});
		const waitingEffort = {
			name: `${t("work.launch.effortLabel")}: ${t("agents.runtime.fromNextTurn")}`,
		};
		const { rerender } = render(
			<PaneChatComposer
				session={running([...page.rows, reported])}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		// The runtime runs High. Extra high waits for the next turn.
		expect(launchRow(waitingEffort.name).hasAttribute("data-disabled")).toBe(false);
		expect(
			launchRow(t("agents.chat.permissionLabel")).hasAttribute("data-disabled"),
		).toBe(true);

		// A turn longer than the page pushes the report out; the composer keeps it.
		rerender(
			<PaneChatComposer session={running(page.rows)} disabled={false} launch={mocks.launch} />,
		);
		expect(launchRow(waitingEffort.name)).toBeTruthy();

		// A pick the runtime takes replaces nothing.
		rerender(
			<PaneChatComposer
				session={running(page.rows)}
				disabled={false}
				launch={{ ...mocks.launch, switching: true, switchingInPlace: true }}
			/>,
		);
		expect(screen.queryByText(t("agents.chat.switching"))).toBeNull();
		expect(launchPill().hasAttribute("disabled")).toBe(true);

		// Between turns, the draft stays and nothing sends until the backend answers.
		const idle = (launch: ComponentProps<typeof PaneChatComposer>["launch"]) => (
			<PaneChatComposer
				session={{ ...running([...page.rows, reported]), activeTurn: undefined }}
				disabled={false}
				launch={launch}
			/>
		);
		rerender(idle({ ...mocks.launch, switching: true, switchingInPlace: true }));
		const input = screen.getByRole("textbox") as HTMLTextAreaElement;
		expect(input.disabled).toBe(false);
		fireEvent.change(input, { target: { value: "next" } });
		const send = () =>
			buttonDisabled(screen.getByRole("button", { name: t("agents.chat.send") }));
		expect(send()).toBe(true);
		rerender(idle(mocks.launch));
		expect(send()).toBe(false);

		// A pick that restarts the runtime says so.
		rerender(
			<PaneChatComposer
				session={running(page.rows)}
				disabled={false}
				launch={{ ...mocks.launch, switching: true }}
			/>,
		);
		expect(screen.getByText(t("agents.chat.switching"))).toBeTruthy();

		// A session that began after the report: what it runs is unknown, so
		// its pills wait for the turn.
		const ready = {
			...reported,
			cursor: { epoch: "timeline-1", sequence: 3 },
			item: {
				...reported.item,
				itemId: "session-ready-2",
				body: { type: "lifecycle" as const, state: "session_ready" as const, detail: null },
			},
		};
		rerender(
			<PaneChatComposer
				session={running([...page.rows, reported, ready])}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		expect(
			launchPill()
				.hasAttribute("disabled"),
		).toBe(true);

		// Another runtime has said nothing: its pills wait for the turn.
		rerender(
			<PaneChatComposer
				session={running(page.rows, { runtimeGeneration: "runtime-2", providerEpoch: "query-2" })}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		expect(
			launchPill()
				.hasAttribute("disabled"),
		).toBe(true);
	});

	it("keeps launch selection available while chat reconnects", () => {
		const reconnecting = session("codex");
		reconnecting.phase = "connecting";
		reconnecting.reconnecting = true;

		render(
			<PaneChatComposer
				session={reconnecting}
				disabled={false}
				launch={mocks.launch}
			/>,
		);

		expect(
			screen.getByRole<HTMLButtonElement>("button", { name: t("work.new.runSettings") }).disabled,
		).toBe(false);
	});

	it("switches the model and drops an effort the new model cannot offer", () => {
		mocks.launch.model = "gpt-5.6-sol";
		mocks.launch.effort = "ultra";
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		openLaunchRow(t("agents.chat.modelLabel"));
		fireEvent.click(screen.getByRole("menuitemradio", { name: "GPT-5.6 Luna" }));
		// Luna has no "ultra" rung — the switch must not smuggle it through.
		expect(
			resolveLastLaunchSelection({
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "default",
			}),
		).toEqual({
			model: "gpt-5.6-luna",
			effort: null,
			permissionMode: "default",
		});
	});

	it("preserves an authoritative skip-permissions selection across a model switch", () => {
		mocks.launch.permissionMode = "skip_permissions";
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		openLaunchRow(t("agents.chat.modelLabel"));
		fireEvent.click(screen.getByRole("menuitemradio", { name: "GPT-5.6 Luna" }));

		expect(
			resolveLastLaunchSelection({
				model: "gpt-5.6-sol",
				effort: "xhigh",
				permissionMode: "skip_permissions",
			}),
		).toEqual({
			model: "gpt-5.6-luna",
			effort: "xhigh",
			permissionMode: "skip_permissions",
		});
	});

	it("switches the permission mode with the danger option marked", () => {
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		openLaunchRow(t("agents.chat.permissionLabel"));
		fireEvent.click(screen.getByRole("menuitemradio", {name: t("agents.chat.permissionSkip")}));
		expect(resolveLastLaunchSelection()).toEqual({
			model: "gpt-5.6-sol",
			effort: "xhigh",
			permissionMode: "skip_permissions",
		});
	});

	it("offers auto-edit as a plain (non-danger) permission mode", () => {
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		openLaunchRow(t("agents.chat.permissionLabel"));
		fireEvent.click(screen.getByRole("menuitemradio", {name: t("agents.chat.permissionAutoEdit")}));
		expect(resolveLastLaunchSelection()).toEqual({
			model: "gpt-5.6-sol",
			effort: "xhigh",
			permissionMode: "auto_edit",
		});
	});

	it("shows the session's reported model when nothing is selected", () => {
		mocks.launch.model = null;
		const value = session("claude");
		if (!value.page) throw new Error("expected page");
		value.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "init-1",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body: {
						type: "provider_evidence",
						namespace: "provider.claude",
						kind: "provider_session_initialized",
						value: { model: "claude-fable-5", permissionMode: "default" },
					},
					createdAtMs: 1,
				},
			},
		];
		render(
			<PaneChatComposer session={value} disabled={false} launch={mocks.launch} />,
		);
		expect(screen.getByText("Fable 5")).toBeTruthy();
	});

	it("keeps unloaded pickers actionable without inventing committed values", () => {
		mocks.launch.loaded = false;
		const view = render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		expect(
			launchPill(),
		).toBeTruthy();
		expect(mocks.launch.switchSelection).not.toHaveBeenCalled();
		view.unmount();

		mocks.launch.loaded = true;
		render(
			<PaneChatComposer
				session={session("unknown-provider")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);
		expect(
			screen.queryByRole("button", { name: t("work.new.runSettings") }),
		).toBeNull();
	});

	it("offers one explicit read retry after launch hydration fails", () => {
		mocks.launch.loaded = false;
		mocks.launch.hydrationError = true;
		render(
			<PaneChatComposer
				session={session("codex")}
				disabled={false}
				launch={mocks.launch}
			/>,
		);

		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));

		expect(mocks.launch.retryHydration).toHaveBeenCalledOnce();
		expect(mocks.launch.switchSelection).not.toHaveBeenCalled();
	});

	it("keeps draft changes off synchronous layout measurement", () => {
		render(<ChatComposer session={session("codex")} disabled={false} />);
		const composer = screen.getByRole("textbox");
		const readScrollHeight = vi.fn(() => 48);
		Object.defineProperty(composer, "scrollHeight", {
			configurable: true,
			get: readScrollHeight,
		});

		fireEvent.change(composer, { target: { value: "한글\nsecond line" } });

		expect(readScrollHeight).not.toHaveBeenCalled();
	});

	it("leaves Enter with the native textarea during IME composition", () => {
		const value = session("codex");
		render(<ChatComposer session={value} disabled={false} />);
		const composer = screen.getByRole("textbox");
		fireEvent.change(composer, { target: { value: "한글" } });

		fireEvent.keyDown(composer, { key: "Enter", isComposing: true });

		expect(value.send).not.toHaveBeenCalled();
	});
});

beforeEach(() => useStore.setState({ chatDrafts: {} }));
