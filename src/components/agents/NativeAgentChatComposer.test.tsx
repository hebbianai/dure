// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { t } from "@/lib/i18n";
import {
	answerNativeAgentApproval,
	sendNativeAgentPrompt,
} from "@/lib/ipc/dureAgentNativeInput";
import { saveTerminalSessionAttachments } from "@/lib/files/sessionFileTransfer";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { stubSmallPictureDrawing } from "@/test/smallPictureStub";
import { pastedFile, pastedPicture } from "@/test/webkitPaste";
import { NativeAgentChatComposer } from "./NativeAgentChatComposer";

vi.mock("@/components/agents/useNativeAgentInputWhileWorking", () => ({
	useNativeAgentInputWhileWorking: () => "idle_only",
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: vi.fn(),
	answerNativeAgentApproval: vi.fn(),
}));
vi.mock("@/lib/files/sessionFileTransfer", () => ({
	saveTerminalSessionAttachments: vi.fn(),
}));

const answers = {
	choices: ["approve", "deny"],
	dialogName: "approve",
} as const;
const UNSHOWN = {
	fileChange: "agents.nativeChat.approval.unshown.file_change",
	other: "agents.nativeChat.approval.unshown.other",
};

/** The composer of an agent that waits on `approvalRequest`. */
function asking(approvalRequest: AgentApprovalRequest) {
	const chat = {
		ownerKey: "owner",
		pending: [],
		livePending: [],
		setPending: vi.fn(),
		setSendError: vi.fn(),
		sending: false,
		setSending: vi.fn(),
		setRequestAnswer: vi.fn(),
	} as Partial<NativeAgentChatState> as NativeAgentChatState;
	return render(
		<NativeAgentChatComposer
			agent={managedAgentFixture()}
			runtime={{
				terminalEpoch: "epoch-one",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
				lifecycle: "running",
				activity: "waiting",
				attention: "approval_required",
				attentionId: "attention-7",
				approvalRequest,
				turnCompletedCount: "1",
			}}
			state="blocked"
			chat={chat}
			onContinueInTerminal={() => {}}
		/>,
	);
}

const answerButtons = () =>
	(["deny", "allow"] as const).map((name) =>
		screen.getByRole("button", { name: t(`agents.chat.${name}`) }),
	);

describe("what an approval card does not show", () => {
	afterEach(() => cleanup());

	it.each([
		["a file's change", "Write", "/tmp/a.ts", UNSHOWN.fileChange],
		["what a page is read for", "WebFetch", "https://example.com", UNSHOWN.other],
	])("says %s is in the terminal, on the way to the answers", (_, toolName, summary, key) => {
		asking({ toolName, summary, ...answers });
		const line = screen.getByText(t(key));
		for (const button of answerButtons()) {
			expect(
				line.compareDocumentPosition(button) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
		}
		// Plain words: the way to the terminal stands under the card already.
		expect(line.closest("button")).toBeNull();
		expect(
			screen.getAllByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		).toHaveLength(1);
	});

	it("says nothing more on a card that shows the whole request, or that leads to the terminal", () => {
		const shown = () =>
			Object.values(UNSHOWN).filter((key) => screen.queryByText(t(key)));
		asking({ toolName: "Bash", summary: "npm test", ...answers, whole: true });
		expect(answerButtons()).toHaveLength(2);
		expect(shown()).toEqual([]);
		cleanup();

		asking({ toolName: "Write", summary: "/tmp/a.ts", choices: [] });
		expect(
			screen.getByText(t("agents.nativeChat.approval.inTerminal")),
		).toBeTruthy();
		expect(shown()).toEqual([]);
	});
});

describe("always allow", () => {
	afterEach(() => {
		cleanup();
		vi.useRealTimers();
	});

	it("answers with the rule the card showed", async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		vi.mocked(answerNativeAgentApproval).mockResolvedValue({
			terminalEpoch: "epoch-one",
			attentionId: "attention-7",
		});
		asking({
			toolName: "Bash",
			summary: "npm run build",
			...answers,
			whole: true,
			alwaysRule: "Bash(npm run *)",
		});
		act(() => vi.advanceTimersByTime(500));
		expect(screen.getByText("Bash(npm run *)")).toBeTruthy();
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.chat.allowAlways") }),
			);
		});
		expect(answerNativeAgentApproval).toHaveBeenCalledWith(
			expect.objectContaining({ expectedTerminalEpoch: "epoch-one" }),
			"attention-7",
			"approve_always",
			{ alwaysRule: "Bash(npm run *)" },
		);
	});

	it("is not offered without its rule", () => {
		asking({
			toolName: "Bash",
			summary: "npm run build",
			...answers,
			whole: true,
		});
		expect(
			screen.queryByRole("button", { name: t("agents.chat.allowAlways") }),
		).toBeNull();
	});
});

describe("a send the terminal didn't take (#4106)", () => {
	afterEach(() => cleanup());

	const failed = (
		code: string,
		onContinueInTerminal?: () => void,
		source: "provider_event" | "process_lifecycle" = "provider_event",
	) => {
		const chat = {
			ownerKey: "owner",
			pending: [],
			livePending: [],
			setPending: vi.fn(),
			sendError: { code, atMs: 1 },
			setSendError: vi.fn(),
			setSending: vi.fn(),
			setRequestAnswer: vi.fn(),
		} as Partial<NativeAgentChatState> as NativeAgentChatState;
		render(
			<NativeAgentChatComposer
				agent={managedAgentFixture()}
				runtime={{
					terminalEpoch: "epoch-one",
					revision: "1",
					observedThroughOutputSeq: "1",
					source,
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
					turnCompletedCount: "1",
				}}
				state="waiting"
				chat={chat}
				onContinueInTerminal={onContinueInTerminal}
			/>,
		);
		return within(screen.getByRole("alert"));
	};
	const openTerminal = { name: t("agents.nativeChat.answer.openTerminal") };

	it("offers the terminal beside the words that say why", () => {
		const open = vi.fn();
		const alert = failed("agent_runtime_native_not_idle", open);
		expect(alert.getByText(t("agents.nativeChat.error.notIdle"))).toBeTruthy();
		fireEvent.click(alert.getByRole("button", openTerminal));
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("says to write in the terminal while the agent has reported nothing since its start", () => {
		const open = vi.fn();
		const alert = failed("agent_runtime_native_not_idle", open, "process_lifecycle");
		expect(alert.getByText(t("agents.nativeChat.error.notReported"))).toBeTruthy();
		fireEvent.click(alert.getByRole("button", openTerminal));
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("offers another try, not the terminal, where the backend didn't take it", () => {
		const alert = failed("backend_reconcile_cli_bootstrap_failed", () => {});
		expect(alert.queryByRole("button", openTerminal)).toBeNull();
		expect(alert.getByRole("button", { name: t("common.retry") })).toBeTruthy();
	});

	it("routes Retry through the form that finishes dictation before Send", () => {
		const alert = failed("backend_reconcile_cli_bootstrap_failed");
		const field = screen.getByRole("textbox") as HTMLTextAreaElement;
		fireEvent.change(field, { target: { value: "again" } });
		const request = vi.spyOn(field.form!, "requestSubmit").mockImplementation(() => {});
		fireEvent.click(alert.getByRole("button", { name: t("common.retry") }));
		expect(request).toHaveBeenCalledTimes(1);
		request.mockRestore();
	});

	it("offers nothing where no terminal can be shown", () => {
		const alert = failed("agent_runtime_native_not_idle");
		expect(alert.queryByRole("button")).toBeNull();
	});
});

describe("attachment retry reuse (#1209)", () => {
	afterEach(() => {
		cleanup();
		vi.clearAllMocks();
	});

	it("reuses saved attachment paths when retrying a failed terminal send", async () => {
		const agent = managedAgentFixture({ id: "agent-retry-1209" });
		const draftIdentity = nativeAgentChatDraftIdentity(agent);
		const file = { fileName: "shot.png", dataB64: "iVBORw0KGgo=" };
		useStore.getState().updateChatDraft(draftIdentity, () => ({
			text: "check this",
			attachments: [file],
		}));

		vi.mocked(saveTerminalSessionAttachments).mockResolvedValue([
			"/tmp/chat-attachments/native-1/shot.png",
		]);
		vi.mocked(sendNativeAgentPrompt)
			.mockRejectedValueOnce(new Error("agent_native_input_busy"))
			.mockResolvedValueOnce({
				terminalEpoch: "epoch-one",
				admittedRevision: "2",
			} as never);

		const chat = {
			ownerKey: "owner-retry",
			pending: [],
			livePending: [],
			setPending: vi.fn(),
			setSendError: vi.fn(),
			sending: false,
			setSending: vi.fn(),
			setRequestAnswer: vi.fn(),
		} as Partial<NativeAgentChatState> as NativeAgentChatState;

		render(
			<NativeAgentChatComposer
				agent={agent}
				runtime={{
					terminalEpoch: "epoch-one",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
					turnCompletedCount: "1",
				}}
				state="waiting"
				chat={chat}
			/>,
		);

		const sendButton = () =>
			screen.getByRole("button", { name: t("agents.chat.send") });
		await act(async () => {
			fireEvent.click(sendButton());
		});
		expect(saveTerminalSessionAttachments).toHaveBeenCalledTimes(1);
		expect(sendNativeAgentPrompt).toHaveBeenCalledTimes(1);

		// Retrying after a failed send (even with edited text) reuses the saved directory.
		act(() => {
			useStore.getState().updateChatDraft(draftIdentity, () => ({
				text: "check this again",
				attachments: [file],
			}));
		});
		await act(async () => {
			fireEvent.click(sendButton());
		});
		expect(saveTerminalSessionAttachments).toHaveBeenCalledTimes(1);
		expect(sendNativeAgentPrompt).toHaveBeenCalledTimes(2);
		expect(
			vi.mocked(sendNativeAgentPrompt).mock.calls[1]?.[1],
		).toContain("/tmp/chat-attachments/native-1/shot.png");
	});
});

describe("matched limit dialog reason", () => {
	afterEach(() => {
		cleanup();
		useAgentAttention.setState({ recoveryLimits: {} });
	});

	it("shows the usage-limit message instead of sending the person to the terminal", () => {
		const agent = managedAgentFixture({ id: "agent-limit-dialog" });
		useAgentAttention.setState({
			recoveryLimits: {
				[agent.id]: {
					agentId: agent.id,
					terminalEpoch: "epoch-limit",
					attentionId: "att-limit",
					resetsAtMs: 1_700_003_600_000,
				},
			},
		});
		const chat = {
			ownerKey: "owner-limit",
			pending: [],
			livePending: [],
			setPending: vi.fn(),
			setSendError: vi.fn(),
			sending: false,
			setSending: vi.fn(),
			setRequestAnswer: vi.fn(),
		} as Partial<NativeAgentChatState> as NativeAgentChatState;

		const runtime = {
			terminalEpoch: "epoch-limit",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event" as const,
			lifecycle: "running" as const,
			activity: "waiting" as const,
			attention: "input_required" as const,
			inputReason: "terminal_dialog" as const,
			attentionId: "att-limit",
			attentionSinceUnixMs: 1_700_000_000_000,
			turnCompletedCount: "1",
		};

		const { rerender } = render(
			<NativeAgentChatComposer
				agent={agent}
				runtime={runtime}
				state="input"
				chat={chat}
				onContinueInTerminal={() => {}}
			/>,
		);
		expect(
			screen.getByText(t("agents.chat.turnFailure.usageLimit")),
		).toBeTruthy();
		expect(
			screen.queryByText(t("agents.nativeChat.reason.attention")),
		).toBeNull();

		// A newer non-limit dialog does not inherit the earlier limit reading.
		rerender(
			<NativeAgentChatComposer
				agent={agent}
				runtime={{ ...runtime, attentionId: "att-other" }}
				state="input"
				chat={chat}
				onContinueInTerminal={() => {}}
			/>,
		);
		expect(
			screen.getByText(t("agents.nativeChat.reason.attention")),
		).toBeTruthy();
		expect(
			screen.queryByText(t("agents.chat.turnFailure.usageLimit")),
		).toBeNull();
	});
});

describe("composer image thumbnails", () => {
	afterEach(() => {
		cleanup();
	});

	it("renders pasted images as small thumbnails and keeps non-image attachments as chips", async () => {
		const stub = stubSmallPictureDrawing();
		try {
			const agent = managedAgentFixture({ id: "agent-thumb-5177" });
			const chat = {
				ownerKey: "owner-thumb",
				pending: [],
				livePending: [],
				setPending: vi.fn(),
				setSendError: vi.fn(),
				sending: false,
				setSending: vi.fn(),
				setRequestAnswer: vi.fn(),
			} as Partial<NativeAgentChatState> as NativeAgentChatState;

			render(
				<NativeAgentChatComposer
					agent={agent}
					runtime={{
						terminalEpoch: "epoch-one",
						revision: "1",
						observedThroughOutputSeq: "1",
						source: "provider_event",
						lifecycle: "running",
						activity: "waiting",
						attention: "none",
						turnCompletedCount: "1",
					}}
					state="waiting"
					chat={chat}
				/>,
			);

			const textbox = screen.getByRole("textbox");
			fireEvent.paste(textbox, pastedPicture());
			fireEvent.drop(textbox, {
				dataTransfer: {
					types: ["Files"],
					files: [pastedFile("build.log", "text/plain", [0x6f, 0x6b])],
				},
			});

			const picture = await screen.findByRole("img", { name: "image.png" });
			const pictureSlot = picture.closest('[data-slot="attachment-picture"]');
			expect(pictureSlot).not.toBeNull();
			expect(picture.getAttribute("title")).toBe("image.png");
			expect(
				document.querySelectorAll('[data-slot="attachment-chip"]'),
			).toHaveLength(1);
			expect(screen.getByText("build.log")).toBeTruthy();

			fireEvent.click(
				within(pictureSlot as HTMLElement).getByRole("button", {
					name: t("agents.chat.attachmentRemove"),
				}),
			);
			expect(screen.queryByRole("img", { name: "image.png" })).toBeNull();
			expect(screen.getByText("build.log")).toBeTruthy();
		} finally {
			stub.restore();
		}
	});
});
