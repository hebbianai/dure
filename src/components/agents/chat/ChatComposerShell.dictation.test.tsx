// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { t } from "@/lib/i18n";

const ipc = vi.hoisted(() => ({
	recording: null as number | null,
	words: null as { settled: string; provisional: string } | null,
	ended: null as "full" | "gone" | null,
	calls: [] as string[],
	/** What the reading waits for. */
	read: Promise.resolve(),
}));

vi.mock("@/lib/ipc/dictation", () => ({
	dictationStatus: async (turn?: number) => ({
		words: turn === ipc.recording ? ipc.words : null,
		model: "ready",
		modelBytes: 1,
		onGraphicsChip: true,
		receivedBytes: 0,
		downloadFailure: null,
		recording: ipc.recording,
		level: 0.3,
		ended: ipc.ended,
	}),
	dictationModelDownload: async () => undefined,
	dictationStart: async (turn: number) => {
		ipc.calls.push("start");
		ipc.recording = turn;
	},
	dictationCancel: async () => {
		ipc.calls.push("cancel");
		ipc.recording = null;
	},
	dictationFinish: async () => {
		ipc.calls.push("finish");
		ipc.recording = null;
		await ipc.read;
		return { text: " 테스트 돌려줘", language: "ko" };
	},
}));

function Composer({ onKeyDown, sent }: { onKeyDown?: () => void; sent?: (draft: string) => void }) {
	const [draft, setDraft] = useState("");
	return (
		<ChatComposerShell
			floating
			onSubmit={() => sent?.(draft)}
			header={<span>notes.pdf</span>}
			input={{ value: draft, onValueChange: setDraft, onKeyDown }}
			action={<ChatComposerSendButton disabled={false} empty={!draft} />}
		/>
	);
}

const microphone = () => document.querySelector<HTMLButtonElement>('[data-slot="chat-composer-dictation"]');
const draft = () => screen.getByLabelText(t("agents.chat.composerLabel")) as HTMLTextAreaElement;
const settle = async () => {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(0);
	});
};

describe("the composer's microphone", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		ipc.recording = null;
		ipc.ended = null;
		ipc.words = null;
		ipc.calls = [];
		ipc.read = Promise.resolve();
	});

	afterEach(() => {
		cleanup();
		vi.useRealTimers();
		Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
	});

	it("is not in a page with no app behind it", () => {
		render(<Composer />);
		expect(microphone()).toBeNull();
	});

	it("replaces the guess at the cursor, announces only new settled phrases and keeps the attachment", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		fireEvent.change(draft(), { target: { value: "먼저 다음" } });
		draft().setSelectionRange(2, 2);
		ipc.words = { settled: "", provisional: "미리" };
		fireEvent.click(microphone()!);
		await settle();
		expect(draft().value).toBe("먼저 미리 다음");
		expect(screen.getByText("미리", { selector: "span" }).classList.contains("text-muted-foreground")).toBe(true);
		expect(screen.getAllByRole("status").some((el) => el.textContent?.includes("미리"))).toBe(false);
		draft().setSelectionRange(0, 0);
		ipc.words = { settled: "테스트", provisional: "돌려" };
		await act(async () => vi.advanceTimersByTimeAsync(120));
		expect(draft().value).toBe("먼저 테스트 돌려 다음");
		expect(draft().selectionStart).toBe(0);
		expect(screen.getAllByRole("status").some((el) => el.textContent === "테스트")).toBe(true);
		fireEvent.click(microphone()!);
		await settle();
		expect(draft().value).toBe("먼저 테스트 돌려줘 다음");
		expect(draft().selectionStart).toBe(0);
		expect(screen.getByText("notes.pdf")).toBeTruthy();
	});

	it("removes only the dictation when Escape interrupts a requested send", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		render(<Composer sent={sent} />);
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		ipc.words = { settled: "테스트", provisional: "돌려" };
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.change(draft(), { target: { value: "테스트 돌려 keep" } });
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		expect(ipc.calls).toEqual(["start", "finish"]);
		fireEvent.keyDown(draft(), { key: "Escape" });
		await settle();
		finish();
		await settle();
		expect(sent).not.toHaveBeenCalled();
		expect(draft().value).toBe(" keep");
		expect(screen.getByText("notes.pdf")).toBeTruthy();
	});

	it("sends once through the latest draft after the last words, even from an empty draft", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		render(<Composer sent={sent} />);
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		const send = screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		expect(send.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(microphone()!);
		await settle();
		expect(send.getAttribute("aria-disabled")).not.toBe("true");
		fireEvent.click(send);
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		expect(ipc.calls).toEqual(["start", "finish"]);
		expect(sent).not.toHaveBeenCalled();
		fireEvent.change(draft(), { target: { value: "please" } });
		finish();
		await settle();
		expect(sent.mock.calls).toEqual([["please 테스트 돌려줘"]]);
	});

	it("defers new guesses while the input method composes", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.compositionStart(draft());
		fireEvent.change(draft(), { target: { value: "말" } });
		ipc.words = { settled: "", provisional: "테스트" };
		await act(async () => vi.advanceTimersByTimeAsync(120));
		expect(draft().value).toBe("말");
		fireEvent.keyDown(draft(), { key: "Escape", isComposing: true });
		fireEvent.compositionEnd(draft());
		await settle();
		expect(draft().value).toBe("말 테스트");
	});

	it("adds what was said to what was typed while it listened", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.change(draft(), { target: { value: "먼저" } });
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		expect(ipc.calls).toEqual(["start", "finish"]);
		expect(draft().value).toBe("먼저 테스트 돌려줘");
	});

	it("keeps what is typed while the words are read, and adds them after it", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		let read = () => {};
		ipc.read = new Promise((resolve) => (read = resolve));
		render(<Composer />);
		fireEvent.change(draft(), { target: { value: "먼저" } });
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		expect(draft().disabled || draft().readOnly).toBe(false);
		fireEvent.change(draft(), { target: { value: "먼저 빌드하고" } });
		read();
		await settle();
		expect(draft().value).toBe("먼저 빌드하고 테스트 돌려줘");
	});

	it("ends the reading on Escape, adds nothing, and dictates again at once", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const own = vi.fn();
		let read = () => {};
		ipc.read = new Promise((resolve) => (read = resolve));
		render(<Composer onKeyDown={own} />);
		fireEvent.change(draft(), { target: { value: "keep" } });
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.keyDown(draft(), { key: "Escape" });
		await settle();
		expect(own).not.toHaveBeenCalled();
		expect(ipc.calls).toEqual(["start", "finish", "cancel"]);
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		// The words of the one before come late, and to nobody.
		read();
		await settle();
		expect(ipc.calls).toEqual(["start", "finish", "cancel", "start"]);
		expect(draft().value).toBe("keep");
		expect(microphone()?.getAttribute("aria-pressed")).toBe("true");
	});

	it("throws the recording away on Escape and keeps the draft", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		// The box's own Escape, which may close it, waits for the next press.
		const own = vi.fn();
		render(<Composer onKeyDown={own} />);
		fireEvent.change(draft(), { target: { value: "keep" } });
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.keyDown(draft(), { key: "Escape" });
		await settle();
		expect(ipc.calls).toEqual(["start", "cancel"]);
		expect(own).not.toHaveBeenCalled();
		expect(draft().value).toBe("keep");
		expect(microphone()?.getAttribute("aria-pressed")).toBe("false");
	});

	it("puts what was heard before a real stop into the message box", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		fireEvent.change(draft(), { target: { value: "먼저" } });
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		ipc.ended = "gone";
		await act(async () => {
			await vi.advanceTimersByTimeAsync(150);
		});
		expect(ipc.calls).toEqual(["start", "finish"]);
		expect(draft().value).toBe("먼저 테스트 돌려줘");
		expect(microphone()?.getAttribute("aria-pressed")).toBe("false");
	});

	it("keeps the cursor in the draft for a mouse, and takes Escape on the microphone too", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		expect(fireEvent.mouseDown(microphone() as HTMLButtonElement)).toBe(false);
		expect(document.activeElement).toBe(draft());
		fireEvent.click(microphone() as HTMLButtonElement);
		await settle();
		fireEvent.keyDown(microphone() as HTMLButtonElement, { key: "Escape" });
		await settle();
		expect(ipc.calls).toEqual(["start", "cancel"]);
	});
});

describe("ChatComposerSendButton", () => {
	afterEach(cleanup);

	it("renders a spinner and aria-busy only when busy is passed", () => {
		const view = render(<ChatComposerSendButton disabled={false} />);
		const button = screen.getByRole("button", { name: t("agents.chat.send") });
		expect(button.getAttribute("aria-busy")).toBeNull();
		expect(button.querySelector(".dure-loader")).toBeNull();

		view.rerender(
			<ChatComposerSendButton
				disabled
				busy
				label={t("agents.quickDispatch.progress.starting")}
			/>,
		);
		const busyButton = screen.getByRole("button", {
			name: t("agents.quickDispatch.progress.starting"),
		});
		expect(busyButton.getAttribute("aria-busy")).toBe("true");
		expect(busyButton.querySelector(".dure-loader")).not.toBeNull();
	});
});
