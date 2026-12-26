// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { t } from "@/lib/i18n";

const ipc = vi.hoisted(() => ({
	recording: null as number | null,
	calls: [] as string[],
}));

vi.mock("@/lib/ipc/dictation", () => ({
	dictationStatus: async () => ({
		model: "ready",
		modelBytes: 1,
		receivedBytes: 0,
		downloadFailure: null,
		recording: ipc.recording,
		level: 0.3,
		ended: false,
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
		return { text: " 테스트 돌려줘", language: "ko" };
	},
}));

function Composer({ onKeyDown }: { onKeyDown?: () => void }) {
	const [draft, setDraft] = useState("");
	return (
		<ChatComposerShell
			floating
			onSubmit={() => {}}
			input={{ value: draft, onValueChange: setDraft, onKeyDown }}
			action={<ChatComposerSendButton disabled={false} />}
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
		ipc.calls = [];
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
