// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { pastedPicture } from "@/test/webkitPaste";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

const ipc = vi.hoisted(() => ({
	model: "ready",
	cpu: false,
	checked: Promise.resolve(),
	recording: null as number | null,
	words: null as { settled: string; provisional: string } | null,
	ended: null as "full" | "gone" | null,
	calls: [] as string[],
	text: "",
	/** What the reading waits for. */
	read: Promise.resolve(),
}));

vi.mock("@/lib/ipc/dictation", () => ({
	dictationStatus: (turn?: number) => ipc.checked.then(() => ({
		words: turn === ipc.recording ? ipc.words : null,
		model: ipc.model,
		modelBytes: 1,
		onGraphicsChip: !ipc.cpu,
		fasterModel: ipc.cpu ? { id: "whisper-base-q5_1", bytes: 59_707_625, installed: false } : null,
		receivedBytes: 0,
		downloadFailure: null,
		recording: ipc.recording,
		level: 0.3,
		ended: ipc.ended,
	})),
	dictationModelDownload: async (modelId?: string, fasterForTurn?: number) => {
		ipc.calls.push(`download:${modelId}:${fasterForTurn}`);
	},
	dictationStart: async (turn: number) => {
		if (ipc.model !== "ready") throw "model_missing";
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
		return { text: ipc.text, language: "ko" };
	},
}));

function Composer({ onKeyDown, sent, scope = "A", target, composition }: {
	onKeyDown?: () => void;
	sent?: (draft: string) => void;
	scope?: string;
	target?: string;
	composition?: () => void;
}) {
	const [draft, setDraft] = useState("");
	const [files, setFiles] = useState<DroppedFilePayload[]>([{ fileName: "notes.pdf", dataB64: "AQ==" }]);
	const submit = () => sent?.(draft);
	const attachments = usePromptAttachments({
		attachments: files,
		setAttachments: setFiles,
		scope,
		submitTarget: target,
		onError: () => {},
		onReadyToSubmit: submit,
	});
	return (
		<ChatComposerShell
			key={scope}
			floating
			onSubmit={submit}
			holdSubmit={attachments.holdSubmit}
			header={files.map((file) => <span key={file.fileName}>{file.fileName}</span>)}
			input={{
				value: draft, onValueChange: setDraft, onKeyDown,
				onCompositionStart: composition, onCompositionEnd: composition,
				...attachments.inputProps,
			}}
			controls={<button type="button" onClick={() => setDraft((v) => `${v}\nqueued`)}>Restore</button>}
			action={<ChatComposerSendButton disabled={false} empty={!draft} />}
		/>
	);
}

const microphone = () => document.querySelector<HTMLButtonElement>('[data-slot="chat-composer-dictation"]');
const draft = () => screen.getByLabelText(t("agents.chat.composerLabel")) as HTMLTextAreaElement;
const dictate = { key: "M", metaKey: true, shiftKey: true };
const settle = async () => {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(0);
	});
};

describe("the composer's microphone", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		ipc.model = "ready";
		ipc.cpu = false;
		ipc.checked = Promise.resolve();
		ipc.recording = null;
		ipc.ended = null;
		ipc.words = null;
		ipc.calls = [];
		ipc.text = " 테스트 돌려줘";
		ipc.read = Promise.resolve();
	});

	afterEach(() => {
		cleanup();
		useStore.setState({ shortcutOverrides: {} });
		vi.useRealTimers();
		Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
	});

	it("is not in a page with no app behind it", () => {
		render(<Composer />);
		expect(microphone()).toBeNull();
		expect(fireEvent.keyDown(draft(), dictate)).toBe(true);
	});

	it("shares one turn between the focused field and its button, leaving the result editable", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		render(<Composer sent={sent} />);
		fireEvent.change(draft(), { target: { value: "먼저 다음" } });
		draft().setSelectionRange(2, 2);
		ipc.words = { settled: "", provisional: "미리" };
		expect(fireEvent.keyDown(document.body, dictate)).toBe(true);
		expect(fireEvent.keyDown(draft(), { ...dictate, isComposing: true })).toBe(true);
		await settle();
		expect(ipc.calls).toEqual([]);
		expect(fireEvent.keyDown(draft(), dictate)).toBe(false);
		await settle();
		expect(draft().value).toBe("먼저 미리 다음");
		expect(fireEvent.keyDown(draft(), { ...dictate, repeat: true })).toBe(false);
		await settle();
		expect(ipc.calls).toEqual(["start"]);
		fireEvent.click(microphone()!);
		await settle();
		expect(draft().value).toBe("먼저 테스트 돌려줘 다음");
		fireEvent.change(draft(), { target: { value: "keep" } });
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.keyDown(draft(), { key: "m", ctrlKey: true, shiftKey: true });
		await settle();
		expect(ipc.calls).toEqual(["start", "finish", "start", "finish"]);
		expect(draft().value).toBe("keep 테스트 돌려줘");
		expect(screen.getByText("notes.pdf")).toBeTruthy();
		expect(sent).not.toHaveBeenCalled();
	});

	it("keeps the rebound shortcut out of Send while the last words arrive", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		const alternate = { key: "Enter", ctrlKey: true };
		useStore.getState().setShortcutOverride("toggle-dictation", { key: "enter", mod: true, shift: false, alt: false });
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		render(<Composer sent={sent} />);
		fireEvent.keyDown(draft(), alternate);
		await settle();
		expect(fireEvent.keyDown(draft(), { key: "Enter", repeat: true })).toBe(false);
		await settle();
		expect(ipc.calls).toEqual(["start"]);
		fireEvent.keyDown(draft(), alternate);
		await settle();
		expect(fireEvent.keyDown(draft(), { ...alternate, repeat: true })).toBe(false);
		finish();
		await settle();
		expect(draft().value).toBe("테스트 돌려줘");
		expect(sent).not.toHaveBeenCalled();
	});

	it("requires a fresh press after the download question takes focus", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		ipc.model = "missing";
		useStore.getState().setShortcutOverride("toggle-dictation", { key: "enter", mod: true, shift: false, alt: false });
		render(<Composer />);
		fireEvent.keyDown(draft(), { key: "Enter", ctrlKey: true });
		await settle();
		const download = screen.getByRole("button", { name: t("agents.chat.dictation.download") });
		expect(document.activeElement).toBe(download);
		expect(fireEvent.keyDown(download, { key: "Enter", repeat: true })).toBe(false);
		expect(fireEvent.keyDown(download, { key: "Enter" })).toBe(true);
	});

	it("lets Escape cancel a start while the model check is pending", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		let respond = () => {};
		ipc.model = "missing";
		ipc.checked = new Promise((resolve) => (respond = resolve));
		render(<Composer />);
		fireEvent.keyDown(draft(), dictate);
		await settle();
		expect(fireEvent.keyDown(draft(), { key: "Escape" })).toBe(false);
		respond();
		await settle();
		expect(ipc.calls).toEqual(["cancel"]);
		expect(ipc.recording).toBeNull();
	});

	it("can start again before a cancelled model check answers", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		let refuse = () => {};
		ipc.model = "missing";
		ipc.checked = new Promise((_, reject) => (refuse = () => reject("not_recording")));
		render(<Composer />);
		fireEvent.keyDown(draft(), dictate);
		await settle();
		fireEvent.keyDown(draft(), { key: "Escape" });
		ipc.model = "ready";
		ipc.checked = Promise.resolve();
		fireEvent.click(microphone()!);
		await settle();
		expect(ipc.calls).toEqual(["cancel", "start"]);
		refuse();
		await settle();
		fireEvent.keyDown(draft(), dictate);
		await settle();
		expect(ipc.calls).toEqual(["cancel", "start", "finish"]);
	});

	it("follows a changed or cleared binding and leaves the saved draft alone on Escape or a switch", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const view = render(<Composer />);
		const alternate = { key: "j", ctrlKey: true };
		act(() => useStore.getState().setShortcutOverride("toggle-dictation", { key: "j", mod: true, shift: false, alt: false }));
		fireEvent.change(draft(), { target: { value: "keep" } });
		ipc.words = { settled: "heard", provisional: "" };
		expect(fireEvent.keyDown(draft(), dictate)).toBe(true);
		expect(fireEvent.keyDown(draft(), alternate)).toBe(false);
		await settle();
		expect(draft().value).toBe("keep heard");
		fireEvent.keyDown(draft(), { key: "Escape" });
		await settle();
		expect(draft().value).toBe("keep");
		fireEvent.keyDown(draft(), alternate);
		await settle();
		view.rerender(<Composer scope="B" />);
		await settle();
		expect(ipc.calls).toEqual(["start", "cancel", "start", "cancel"]);
		expect(draft().value).toBe("keep");
		expect(screen.getByText("notes.pdf")).toBeTruthy();
		act(() => useStore.getState().setShortcutOverride("toggle-dictation", null));
		expect(fireEvent.keyDown(draft(), alternate)).toBe(true);
		expect(fireEvent.keyDown(draft(), dictate)).toBe(true);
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
		expect(document.querySelector('[aria-live="polite"]')?.textContent).toBe("");
		draft().setSelectionRange(0, 0);
		ipc.words = { settled: "테스트", provisional: "돌려" };
		await act(async () => vi.advanceTimersByTimeAsync(120));
		expect(draft().value).toBe("먼저 테스트 돌려 다음");
		expect(draft().selectionStart).toBe(0);
		expect(document.querySelector('[aria-live="polite"]')?.textContent).toBe("테스트");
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

	it("keeps text restored to the draft during a reading", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		ipc.words = { settled: "테스트", provisional: "돌려" };
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.click(screen.getByText("Restore"));
		fireEvent.click(microphone()!);
		await settle();
		expect(draft().value).toBe("테스트 돌려줘\nqueued");
	});

	it("leaves the new recipient out of a Send waiting for speech", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		const view = render(<Composer sent={sent} />);
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		view.rerender(<Composer sent={sent} scope="B" />);
		finish();
		await settle();
		expect(sent).not.toHaveBeenCalled();
		expect(draft().value).toBe("");
	});

	it("keeps the draft and requires another Send after the target changes", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		const view = render(<Composer sent={sent} target="one" />);
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		view.rerender(<Composer sent={sent} target="two" />);
		finish();
		await settle();
		expect(sent).not.toHaveBeenCalled();
		expect(draft().value).toBe("테스트 돌려줘");
		expect(screen.getByText("notes.pdf")).toBeTruthy();
	});

	it("waits for a pasted picture even if speech finishes first in silence", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		render(<Composer sent={sent} />);
		ipc.text = "";
		let finish!: (bytes: ArrayBuffer) => void;
		fireEvent.change(draft(), { target: { value: "keep" } });
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.paste(draft(), pastedPicture(() => new Promise((resolve) => (finish = resolve))));
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		expect(sent).not.toHaveBeenCalled();
		finish(new Uint8Array([4]).buffer);
		await settle();
		expect(screen.getByText("image.png")).toBeTruthy();
		expect(sent.mock.calls).toEqual([["keep"]]);
	});

	it("does not send without a file that failed before the last words arrived", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const sent = vi.fn();
		render(<Composer sent={sent} />);
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.paste(draft(), pastedPicture(() => Promise.reject(new Error("gone"))));
		fireEvent.keyDown(draft(), { key: "Enter" });
		await settle();
		finish();
		await settle();
		expect(sent).not.toHaveBeenCalled();
		expect(draft().value).toBe("테스트 돌려줘");
	});

	it("announces two identical phrases separately", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		ipc.words = { settled: "go", provisional: "" };
		fireEvent.click(microphone()!);
		await settle();
		const first = screen.getByText("go", { selector: '[aria-live="polite"] span' });
		ipc.words = { settled: "go go", provisional: "" };
		await act(async () => vi.advanceTimersByTimeAsync(120));
		expect(screen.getByText("go", { selector: '[aria-live="polite"] span' })).not.toBe(first);
	});

	it("keeps the whole pasted replacement of a guess on Escape", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		ipc.words = { settled: "", provisional: "cat" };
		fireEvent.click(microphone()!);
		await settle();
		draft().select();
		fireEvent(draft(), new InputEvent("beforeinput", { inputType: "insertFromPaste" }));
		fireEvent.change(draft(), { target: { value: "car" } });
		fireEvent.keyDown(draft(), { key: "Escape" });
		await settle();
		expect(draft().value).toBe("car");
	});

	it("defers new guesses while the input method composes", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		const composition = vi.fn();
		const own = vi.fn();
		render(<Composer composition={composition} onKeyDown={own} />);
		fireEvent.click(microphone()!);
		await settle();
		fireEvent.compositionStart(draft());
		fireEvent.change(draft(), { target: { value: "말" } });
		ipc.words = { settled: "", provisional: "테스트" };
		await act(async () => vi.advanceTimersByTimeAsync(120));
		expect(draft().value).toBe("말");
		fireEvent.keyDown(draft(), { key: "Escape", isComposing: true });
		fireEvent.compositionEnd(draft());
		expect(composition).toHaveBeenCalledTimes(2);
		expect(own).not.toHaveBeenCalled();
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

	it("requests a faster model for this reading without sending or losing the draft", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		ipc.cpu = true;
		const sent = vi.fn();
		let finish = () => {};
		ipc.read = new Promise((resolve) => (finish = resolve));
		render(<Composer sent={sent} />);
		fireEvent.click(microphone()!);
		await settle();
		const turn = ipc.recording;
		fireEvent.click(microphone()!);
		await settle();
		await act(async () => vi.advanceTimersByTimeAsync(10_100));
		fireEvent.click(screen.getByRole("button", {
			name: t("agents.chat.dictation.downloadFaster", { model: "Whisper Base", size: "57 MB" }),
		}));
		await settle();
		expect(ipc.calls).toEqual(["start", "finish", `download:whisper-base-q5_1:${turn}`]);
		fireEvent.change(draft(), { target: { value: "먼저" } });
		finish();
		await settle();
		expect(draft().value).toBe("먼저 테스트 돌려줘");
		expect(sent).not.toHaveBeenCalled();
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

	it("lets Escape discard a held press without its release disturbing the next shortcut turn", async () => {
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
		render(<Composer />);
		const mic = microphone()!;
		mic.setPointerCapture = vi.fn();
		const mouse = { pointerId: 1, pointerType: "mouse", isPrimary: true, button: 0 };
		fireEvent.pointerDown(mic, mouse);
		fireEvent.mouseDown(mic);
		await settle();
		expect(document.activeElement).toBe(draft());
		expect(fireEvent.keyDown(draft(), { key: "Escape" })).toBe(false);
		await settle();
		expect(ipc.calls).toEqual(["start", "cancel"]);
		expect(ipc.recording).toBeNull();
		fireEvent.keyDown(draft(), dictate);
		await settle();
		fireEvent.lostPointerCapture(mic, mouse);
		fireEvent.click(mic, { detail: 1 });
		await settle();
		expect(ipc.calls).toEqual(["start", "cancel", "start"]);
		expect(mic.getAttribute("aria-pressed")).toBe("true");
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
