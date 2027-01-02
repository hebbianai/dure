// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { openWorkMessage } from "@/lib/agents/attachmentPrompt";
import { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { AgentInputDeliveryV1 } from "@/lib/ipc/dureAgentConversation";
import { dureBackendInvokeFailure } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import {
	conversationClientFixture,
	memorySubmissionStore,
} from "@/test/agentConversationClientFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { pastedPicture } from "@/test/webkitPaste";
import { privateDetailRefusal } from "@/test/privateDetailRefusal";
import workMessages from "../../../../crates/dure-app/testdata/work-message-v1.json";

vi.mock("@/lib/ipc", () => ({
	saveChatAttachments: vi.fn(async () => ["/saved/image.png"]),
}));

const ADDRESS = "kim@example.com";
const TEXT = `Write to ${ADDRESS} about the date`;
const EMAIL_SENTENCE =
	"The message has an email address, so it wasn't sent to the cloud. Change it, or send it again as it is.";
const IDENTITY = chatComposerSessionFixture("codex").draftIdentity;

type Delivery = {
	readonly id: string;
	readonly input: string;
};

/** The cloud's half of `deliver_input`: a text with a private detail is
 * refused, and again under the same ID; under a new one it is taken. */
function cloudBackend(kinds: readonly string[] | undefined) {
	const pressed = new Map<string, string>();
	const asked: Delivery[] = [];
	const taken: Delivery[] = [];
	let lost = false;
	let held: Promise<void> | undefined;
	return {
		asked,
		taken,
		loseNextAnswer: () => { lost = true; },
		holdAnswers(until: Promise<void>) { held = until; },
		async deliver(request: { clientMessageId: string; input: string }): Promise<AgentInputDeliveryV1> {
			const one = { id: request.clientMessageId, input: request.input };
			asked.push(one);
			await held;
			if (lost) {
				lost = false;
				throw new Error("Delivery response lost");
			}
			if (one.input.includes("example.com")) {
				const first = pressed.get(one.input);
				if (first === undefined || first === one.id) {
					pressed.set(one.input, one.id);
					throw dureBackendInvokeFailure(privateDetailRefusal(kinds), "transport", "common.failed");
				}
			}
			taken.push(one);
			return "started";
		},
	};
}

function Composer({ controller, base }: {
	controller: AgentChatSessionController;
	base: AgentChatSessionView;
}) {
	const snapshot = useSyncExternalStore(controller.subscribe, controller.getSnapshot);
	return (
		<ChatComposer
			disabled={false}
			session={{
				...base,
				...snapshot,
				send: (input, restore, editOf) => controller.send(input, restore, editOf),
				retryTurn: (restore) => controller.retryTurn(restore),
				editRetryableTurn: (restore, exit) => controller.editRetryableTurn(restore, exit),
				dequeueMessage: (id, restore) => controller.dequeueMessage(id, restore),
			}}
		/>
	);
}

async function cloudChat({
	provider = "codex",
	kinds = ["email"],
	change = (_page: AgentTimelinePageV1) => {},
}: {
	provider?: string;
	kinds?: readonly string[];
	change?: (page: AgentTimelinePageV1) => void;
} = {}) {
	const base = chatComposerSessionFixture(provider);
	const page: AgentTimelinePageV1 = {
		...base.page!,
		liveText: [],
		rows: [],
		place: { kind: "cloud" },
		finalCursor: { epoch: "timeline-1", sequence: 0 },
	};
	change(page);
	const backend = cloudBackend(kinds);
	const client = conversationClientFixture(() => page, {
		deliverInput: vi.fn((request) => backend.deliver(request)),
	});
	const { store, stored } = memorySubmissionStore();
	const controller = new AgentChatSessionController({
		agentId: "agent-1",
		interactionSessionId: "interaction-1",
		client,
		submissionStore: store,
	});
	controller.start();
	stops.push(() => controller.stop());
	await vi.waitFor(() => expect(controller.getSnapshot().phase).toBe("ready"));
	const open = () => render(<Composer controller={controller} base={base} />);
	return { backend, client, controller, stored, open, view: open() };
}

const stops: (() => void)[] = [];
const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
const sendAnyway = () => screen.getByRole<HTMLButtonElement>("button", { name: "Send anyway" });
const write = (value: string) => fireEvent.change(field(), { target: { value } });
const press = async (act_: () => void) => act(async () => act_());
const send = () => press(() => fireEvent.keyDown(field(), { key: "Enter" }));
const sentence = () => document.querySelector('[data-slot="private-refusal"] p')?.textContent;

beforeEach(() => setLang("en"));
afterEach(() => {
	cleanup();
	for (const stop of stops.splice(0)) stop();
	useStore.setState({
		chatDrafts: {},
		chatDraftMoves: {},
		chatDraftEpochs: {},
		chatDraftMoveReceipts: {},
	});
});

describe.each(["codex", "claude", "antigravity"])("a private detail in a message for a %s cloud", (provider) => {
	it("gives the text back with one sentence and one button, which sends it once as a new message", async () => {
		const chat = await cloudChat({ provider });
		write(TEXT);
		await send();

		expect(field().value).toBe(TEXT);
		expect(sentence()).toBe(EMAIL_SENTENCE);
		expect(screen.queryByRole("alert")).toBeNull();
		expect(screen.queryByRole("button", { name: "Retry same send" })).toBeNull();
		// Nothing of it stays but the draft.
		expect(chat.controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(JSON.stringify(chat.controller.getSnapshot())).not.toContain(ADDRESS);
		expect(chat.stored.size).toBe(0);

		const button = sendAnyway();
		await press(() => { button.click(); button.click(); });

		const [refused, again, ...more] = chat.backend.asked;
		expect(more).toEqual([]);
		expect(again.input).toBe(TEXT);
		expect(again.id).not.toBe(refused.id);
		expect(chat.backend.taken).toEqual([again]);
		expect(field().value).toBe("");
		expect(sentence()).toBeUndefined();
	});
});

describe("a private detail in a message for a cloud", () => {
	it("sends the unchanged text with the composer's own send as Send anyway does", async () => {
		const chat = await cloudChat();
		write(TEXT);
		await send();
		await send();
		expect(chat.backend.taken).toEqual([{ id: chat.backend.asked[1].id, input: TEXT }]);
		expect(chat.backend.asked[1].id).not.toBe(chat.backend.asked[0].id);
	});

	it("names each kind once, as New does, and no line", async () => {
		await cloudChat({ kinds: ["home_path", "email", "email", "login", "private_host", "key"] });
		write(TEXT);
		await send();
		expect(sentence()).toBe(
			"The message has a home folder path, an email address, a Dure login, a computer name or network address, and a key or token, so it wasn't sent to the cloud. Change it, or send it again as it is.",
		);
	});

	it("names none where the list can't be read, and shows none of the backend's text", async () => {
		await cloudChat({ kinds: ["email", "a kind of a newer backend"] });
		write(TEXT);
		await send();
		expect(sentence()).toBe(
			"The message may have private details, so it wasn't sent to the cloud. Change it, or send it again as it is.",
		);
		expect(document.body.textContent).not.toContain("backend's own words");
	});

	it("says it in Korean with the particle the last kind takes", async () => {
		await act(async () => {
			await ensureLangLoaded("ko");
			setLang("ko");
		});
		const chat = await cloudChat();
		write(TEXT);
		await send();
		expect(sentence()).toBe(
			"메시지에 이메일 주소가 있어 클라우드로 보내지 않았습니다. 수정하거나 그대로 다시 보내세요.",
		);
		chat.view.unmount();
		cleanup();
		await cloudChat({ kinds: ["key"] });
		write(`${TEXT}!`);
		await send();
		expect(sentence()).toContain("메시지에 키 또는 토큰이 있어");
		cleanup();
		await cloudChat({ kinds: ["project_rule"] });
		write(`${TEXT}!!`);
		await send();
		expect(sentence()).toContain("메시지에 프로젝트 비공개 규칙 일치 항목이 있어");
	});

	it("goes once the text is changed, also where it is written back", async () => {
		await cloudChat();
		write(TEXT);
		await send();
		write(`${TEXT}.`);
		expect(sentence()).toBeUndefined();
		expect(screen.queryByRole("button", { name: "Send anyway" })).toBeNull();
		write(TEXT);
		expect(sentence()).toBeUndefined();
	});

	it("stands when the person comes back to the conversation and the text is the same", async () => {
		const chat = await cloudChat();
		write(TEXT);
		await send();
		chat.view.unmount();
		chat.open();
		expect(field().value).toBe(TEXT);
		expect(sentence()).toBe(EMAIL_SENTENCE);

		cleanup();
		act(() => useStore.getState().updateChatDraft(IDENTITY, (draft) => ({ ...draft, text: "Something else" })));
		chat.open();
		expect(sentence()).toBeUndefined();
	});

	it("is there when the refusal comes after the person left the conversation", async () => {
		const chat = await cloudChat();
		let answer = () => {};
		chat.backend.holdAnswers(new Promise((resolve) => { answer = resolve; }));
		write(TEXT);
		await send();
		chat.view.unmount();
		await press(() => answer());
		expect(chat.stored.size).toBe(0);
		chat.open();
		expect(field().value).toBe(TEXT);
		expect(sentence()).toBe(EMAIL_SENTENCE);
	});

	it("loses nothing of what was written meanwhile, and offers no button for a text that was not refused", async () => {
		const chat = await cloudChat();
		let answer = () => {};
		chat.backend.holdAnswers(new Promise((resolve) => { answer = resolve; }));
		write(TEXT);
		await send();
		write("And one more thing");
		await press(() => answer());
		expect(field().value).toBe(`${TEXT}\nAnd one more thing`);
		expect(sentence()).toBe(EMAIL_SENTENCE);
		expect(screen.queryByRole("button", { name: "Send anyway" })).toBeNull();
	});

	it("gives the files back too, and sends the very same bytes again", async () => {
		const chat = await cloudChat();
		write(TEXT);
		await press(() => fireEvent.paste(field(), pastedPicture()));
		await send();
		await vi.waitFor(() => expect(sentence()).toBe(EMAIL_SENTENCE));
		expect(field().value).toContain("/saved/image.png");
		await press(() => sendAnyway().click());
		expect(chat.backend.taken.map(({ input }) => input)).toEqual([chat.backend.asked[0].input]);
	});

	it("keeps the ID of a repeat after a lost answer, and gives the text back when that is refused", async () => {
		const chat = await cloudChat();
		chat.backend.loseNextAnswer();
		write(TEXT);
		await send();
		expect(field().value).toBe("");
		await press(() => screen.getByRole("button", { name: "Retry same send" }).click());

		const [lost, again] = chat.backend.asked;
		expect(again).toEqual(lost);
		expect(field().value).toBe(TEXT);
		expect(sentence()).toBe(EMAIL_SENTENCE);
		expect(chat.controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(chat.stored.size).toBe(0);

		await press(() => sendAnyway().click());
		expect(chat.backend.taken).toEqual([{ id: chat.backend.asked[2].id, input: TEXT }]);
		expect(chat.backend.asked[2].id).not.toBe(lost.id);
	});

	it("holds for a message that joins the running turn", async () => {
		const chat = await cloudChat({
			change: (page) => { page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" }; },
		});
		write(TEXT);
		await send();
		expect(field().value).toBe(TEXT);
		await press(() => sendAnyway().click());
		expect(chat.backend.taken).toHaveLength(1);
	});

	it("gives a changed message of Work back as that message, and sends the very same bytes again", async () => {
		const [{ prompt }] = workMessages.messages;
		const chat = await cloudChat();
		const ID = "team-mention-0123456789abcdef0123456789abcdef";
		const { words } = openWorkMessage(prompt)!;
		act(() =>
			useStore.getState().updateChatDraft(IDENTITY, () => ({
				text: words,
				attachments: [],
				workMessage: { clientMessageId: ID, input: prompt },
			})),
		);
		write(TEXT);
		await send();
		expect(field().value).toBe(TEXT);
		expect(screen.getByText("Editing your message from Work")).toBeTruthy();
		await press(() => sendAnyway().click());
		const [refused, again] = chat.backend.asked;
		expect(again.input).toBe(refused.input);
		expect(again.id).not.toBe(refused.id);
		expect(again.id).toMatch(/^team-mention-0123456789abcdef0123456789abcdef-edited/);
		expect(chat.backend.taken).toEqual([again]);
	});

	it("leaves the record of a message that no draft can take, and says why there", async () => {
		const [{ prompt }] = workMessages.messages;
		const chat = await cloudChat();
		let answer = () => {};
		chat.backend.holdAnswers(new Promise((resolve) => { answer = resolve; }));
		write(TEXT);
		await send();
		act(() =>
			useStore.getState().updateChatDraft(IDENTITY, () => ({
				text: "Another",
				attachments: [],
				workMessage: { clientMessageId: "team-mention-1", input: prompt },
			})),
		);
		await press(() => answer());
		expect(field().value).toBe("Another");
		expect(screen.getByRole("alert").textContent).toContain(EMAIL_SENTENCE);
		expect(chat.stored.size).toBe(1);
	});

	it("keeps nothing of a message whose sender has its own words", async () => {
		const chat = await cloudChat();
		await act(async () => {
			await expect(chat.controller.send(TEXT)).rejects.toThrow("cloud_task_private");
		});
		expect(chat.stored.size).toBe(0);
		expect(chat.controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(JSON.stringify(chat.controller.getSnapshot())).not.toContain(ADDRESS);
	});

	it("logs nothing of what was found", async () => {
		const logs = (["log", "info", "warn", "error"] as const).map((level) => vi.spyOn(console, level));
		const chat = await cloudChat();
		write(TEXT);
		await send();
		await press(() => sendAnyway().click());
		expect(chat.backend.taken).toHaveLength(1);
		for (const log of logs) {
			expect(JSON.stringify(log.mock.calls)).not.toContain(ADDRESS);
			log.mockRestore();
		}
	});

	it("is reached with the keyboard alone, and Escape changes nothing", async () => {
		await cloudChat();
		write(TEXT);
		await send();
		const button = sendAnyway();
		expect(button.tabIndex).toBe(0);
		// Before the field, in the order it is read.
		expect(button.compareDocumentPosition(field()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		button.focus();
		fireEvent.keyDown(button, { key: "Escape" });
		expect(sentence()).toBe(EMAIL_SENTENCE);
		expect(field().value).toBe(TEXT);
		// The button goes with what it sent, so writing goes on in the field.
		await press(() => button.click());
		expect(document.activeElement).toBe(field());
	});
});
