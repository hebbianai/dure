// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ChatComposerDictationButton, ChatComposerDictationLine } from "@/components/agents/chat/ChatComposerDictation";
import { useDictation } from "@/components/agents/chat/useDictation";
import type { DictationProvider, DictationStatus } from "@/lib/dictation/dictationProvider";
import { withDictation } from "@/lib/dictation/dictationText";
import { currentLang, setLang, t } from "@/lib/i18n";
import { dismissToast, subscribeToast, type ToastItem } from "@/lib/toast";
import { setDesktopPlatform } from "@/test/desktopPlatform";

const MODEL_BYTES = 547 * 1024 * 1024;

/** A provider a test drives: it records the calls and answers `status` with
 * what the test last set. */
function fakeProvider(initial: Partial<DictationStatus> = {}) {
	const state = {
		status: {
			model: "ready",
			modelBytes: MODEL_BYTES,
			onGraphicsChip: true,
			receivedBytes: 0,
			downloadFailure: null,
			recording: null,
			level: 0,
			ended: null,
			...initial,
		} as DictationStatus,
		said: "안녕하세요 hello",
		refuse: null as string | null,
	};
	const calls: string[] = [];
	const provider: DictationProvider = {
		available: () => true,
		status: async () => state.status,
		prepare: async () => {
			calls.push("prepare");
			state.status = { ...state.status, model: "downloading" };
		},
		start: async (turn) => {
			if (state.status.model !== "ready") throw "model_missing";
			calls.push("start");
			if (state.refuse) throw state.refuse;
			state.status = { ...state.status, recording: turn, level: 0.6, ended: null };
		},
		cancel: async (turn) => {
			calls.push("cancel");
			// One that is not open is no recording of this number.
			if (state.status.recording === turn) state.status = { ...state.status, recording: null };
		},
		finish: async (turn) => {
			calls.push("finish");
			expect(turn).toBe(state.status.recording);
			state.status = { ...state.status, recording: null };
			return { text: state.said, language: "ko" };
		},
	};
	return { provider, state, calls };
}

function Composer({
	provider,
	disabled,
	onScreen,
}: {
	provider: DictationProvider;
	disabled?: boolean;
	onScreen?: boolean;
}) {
	const [draft, setDraft] = useState("fix this");
	const dictation = useDictation({
		provider,
		onScreen,
		locked: disabled,
		onText: (said) => setDraft((now) => withDictation(now, said)),
	});
	return (
		<div>
			<ChatComposerDictationLine dictation={dictation} />
			<output data-testid="draft">{draft}</output>
			<ChatComposerDictationButton dictation={dictation} />
		</div>
	);
}

const button = () => document.querySelector<HTMLButtonElement>('[data-slot="chat-composer-dictation"]');
const mouse = { pointerId: 1, pointerType: "mouse", isPrimary: true, button: 0, buttons: 1 };
function mouseButton() {
	const mic = button()!;
	mic.setPointerCapture = vi.fn();
	const hit = vi.fn<() => Element>(() => mic);
	Object.defineProperty(document, "elementFromPoint", { configurable: true, value: hit });
	onTestFinished(() => { Reflect.deleteProperty(document, "elementFromPoint"); });
	return { mic, hit };
}
/** A named button that is off keeps its tooltip, so it says so through ARIA. */
const off = () => button()?.getAttribute("aria-disabled") === "true";
const line = () => document.querySelector('[data-slot="chat-composer-dictation-line"]')?.textContent;
const press = async () => {
	await act(async () => {
		fireEvent.click(button() as HTMLButtonElement);
		await vi.advanceTimersByTimeAsync(0);
	});
};
const wait = async (ms: number) => {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(ms);
	});
};

describe("composer dictation", () => {
	let toasts: readonly ToastItem[] = [];
	let stop = () => {};

	beforeEach(() => {
		vi.useFakeTimers();
		toasts = [];
		stop = subscribeToast((next) => {
			toasts = next;
		});
	});

	afterEach(() => {
		for (const toast of toasts) dismissToast(toast.id);
		stop();
		cleanup();
		vi.useRealTimers();
	});

	it("puts what was said at the end of the draft, in whatever language it was", async () => {
		const { provider, calls } = fakeProvider();
		render(<Composer provider={provider} />);
		expect(button()?.getAttribute("aria-label")).toBe(t("agents.chat.dictation.start"));

		await press();
		expect(calls).toEqual(["start"]);
		expect(button()?.getAttribute("aria-pressed")).toBe("true");
		expect(button()?.getAttribute("aria-label")).toBe(t("agents.chat.dictation.stop"));
		expect(line()).toBe(t("agents.chat.dictation.listening"));

		await press();
		expect(calls).toEqual(["start", "finish"]);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(line()).toBeUndefined();
		expect(button()?.getAttribute("aria-pressed")).toBe("false");
	});

	it("requests the microphone on the press even when a status read is slow", async () => {
		const { provider, calls } = fakeProvider();
		const delayed: DictationProvider = { ...provider, status: () => new Promise(() => {}) };
		render(<Composer provider={delayed} />);
		await press();
		expect(calls).toEqual(["start"]);
		expect(line()).toBe(t("agents.chat.dictation.listening"));
	});

	it("starts before release, consumes that click and lets the next click stop immediately", async () => {
		const { provider, calls } = fakeProvider();
		render(<Composer provider={provider} />);
		const { mic } = mouseButton();
		fireEvent.pointerDown(mic, mouse);
		expect(calls).toEqual(["start"]);
		expect(mic.getAttribute("aria-pressed")).toBe("true");
		await wait(0);
		expect(line()).toBe(t("agents.chat.dictation.listening"));
		fireEvent.pointerUp(mic, mouse);
		fireEvent.lostPointerCapture(mic, mouse);
		fireEvent.click(mic, { detail: 1 });
		await wait(0);
		fireEvent.pointerDown(mic, mouse);
		fireEvent.pointerUp(mic, mouse);
		expect(calls).toEqual(["start"]);
		fireEvent.click(mic, { detail: 2 });
		await wait(0);
		expect(calls).toEqual(["start", "finish"]);
	});

	it.each(["drag off and back", "outside release", "pointercancel", "lost capture", "blur", "hidden"])(
		"discards the press on %s, even if the browser sends a click",
		async (reason) => {
			const { provider, state, calls } = fakeProvider();
			render(<Composer provider={provider} />);
			const { mic, hit } = mouseButton();
			fireEvent.pointerDown(mic, mouse);
			await wait(0);
			state.status = { ...state.status, ended: "gone" };
			await wait(150);
			if (reason === "drag off and back") {
				hit.mockReturnValueOnce(document.body);
				fireEvent.pointerMove(mic, mouse);
			}
			if (reason === "outside release") hit.mockReturnValueOnce(document.body);
			if (reason === "pointercancel") fireEvent.pointerCancel(mic, mouse);
			if (reason === "lost capture") fireEvent.lostPointerCapture(mic, mouse);
			if (reason === "blur") fireEvent(window, new Event("blur"));
			if (reason === "hidden") fireEvent(document, new Event("visibilitychange"));
			fireEvent.pointerUp(mic, mouse);
			fireEvent.click(mic, { detail: 1 });
			await wait(0);
			expect(calls).toEqual(["start", "cancel"]);
			expect(state.status.recording).toBeNull();
			expect(mic.getAttribute("aria-pressed")).toBe("false");
			expect(screen.getByTestId("draft").textContent).toBe("fix this");
			expect(toasts).toEqual([]);
			await press();
			expect(calls).toEqual(["start", "cancel", "start"]);
		},
	);

	it("keeps the download question behind a completed press", async () => {
		const { provider, calls } = fakeProvider({ model: "missing" });
		render(<Composer provider={provider} />);
		const { mic } = mouseButton();
		fireEvent.pointerDown(mic, mouse);
		await wait(0);
		expect(screen.queryByRole("alertdialog")).toBeNull();
		fireEvent.pointerCancel(mic, mouse);
		await wait(0);
		expect(screen.queryByRole("alertdialog")).toBeNull();
		fireEvent.pointerDown(mic, mouse);
		fireEvent.pointerUp(mic, mouse);
		await wait(0);
		expect(screen.getByRole("alertdialog")).toBeTruthy();
		expect(calls).toEqual(["cancel"]);
	});

	it("closes a cancelled opening again if the provider starts late", async () => {
		const { provider, state, calls } = fakeProvider();
		let ready = () => {};
		const pending = new Promise<void>((resolve) => { ready = resolve; });
		const start = provider.start;
		provider.start = async (turn) => {
			await pending;
			await start(turn);
		};
		render(<Composer provider={provider} />);
		const { mic } = mouseButton();
		fireEvent.pointerDown(mic, mouse);
		fireEvent.pointerCancel(mic, mouse);
		await wait(0);
		expect(calls).toEqual(["cancel"]);
		ready();
		await wait(0);
		expect(calls).toEqual(["cancel", "start", "cancel"]);
		expect(state.status.recording).toBeNull();
		expect(toasts).toEqual([]);
	});

	it("keeps a possible permission prompt and non-mouse activation on click", async () => {
		const { provider, calls } = fakeProvider();
		const view = render(<Composer provider={{ ...provider, mayPrompt: true }} />);
		const { mic } = mouseButton();
		fireEvent.pointerDown(mic, mouse);
		expect(calls).toEqual([]);
		await press();
		expect(calls).toEqual(["start"]);
		await press();
		view.rerender(<Composer provider={provider} />);
		setDesktopPlatform("macos");
		fireEvent.pointerDown(mic, { ...mouse, ctrlKey: true });
		fireEvent.click(mic, { detail: 1, ctrlKey: true });
		for (const pointer of [{ button: 2 }, { isPrimary: false }, { pointerType: "pen" }, { pointerType: "touch" }]) {
			fireEvent.pointerDown(mic, { ...mouse, ...pointer });
		}
		expect(calls).toEqual(["start", "finish"]);
		fireEvent.click(mic, { detail: 1 });
		await wait(0);
		expect(calls).toEqual(["start", "finish", "start"]);
	});

	it("shows how loud the microphone is while it listens", async () => {
		const { provider, state } = fakeProvider();
		render(<Composer provider={provider} />);
		await press();
		await wait(150);
		const loud = button()?.style.boxShadow;
		state.status = { ...state.status, level: 0 };
		await wait(150);
		expect(button()?.style.boxShadow).not.toBe(loud);
	});

	it("asks before it downloads the model, and downloads only on a yes", async () => {
		const { provider, state, calls } = fakeProvider({ model: "missing" });
		render(<Composer provider={provider} />);
		await press();
		expect(calls).toEqual([]);
		const question = t("agents.chat.dictation.downloadQuestion", { size: "547 MB" });
		expect(screen.getByRole("alertdialog").getAttribute("aria-label")).toBe(question);

		await act(async () => {
			fireEvent.click(screen.getByText(t("agents.chat.dictation.download")));
			await vi.advanceTimersByTimeAsync(0);
		});
		expect(calls).toEqual(["prepare"]);
		state.status = { ...state.status, receivedBytes: MODEL_BYTES / 2 };
		await wait(600);
		expect(line()).toBe(t("agents.chat.dictation.downloading", { percent: 50 }));
		expect(off()).toBe(true);

		state.status = { ...state.status, model: "ready" };
		await wait(600);
		expect(line()).toBeUndefined();
		expect(toasts.map((toast) => toast.text)).toEqual([t("agents.chat.dictation.ready")]);
		// The microphone opens only on the next press.
		expect(calls).toEqual(["prepare"]);
	});

	it("leaves the model where it is when the question is cancelled", async () => {
		const { provider, calls } = fakeProvider({ model: "missing" });
		render(<Composer provider={provider} />);
		await press();
		await act(async () => {
			fireEvent.click(screen.getByText(t("common.cancel")));
		});
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(calls).toEqual([]);
	});

	it("tells only the composer in sight that the model is ready", async () => {
		const { provider, state } = fakeProvider({ model: "downloading" });
		const view = render(<Composer provider={provider} />);
		await press();
		view.rerender(<Composer provider={provider} onScreen={false} />);
		state.status = { ...state.status, model: "ready" };
		await wait(600);
		expect(line()).toBeUndefined();
		expect(toasts).toEqual([]);
	});

	it("says why a download stopped", async () => {
		const { provider, state } = fakeProvider({ model: "downloading" });
		render(<Composer provider={provider} />);
		await press();
		state.status = { ...state.status, model: "missing", downloadFailure: "model_corrupt" };
		await wait(600);
		expect(toasts.map((toast) => [toast.severity, toast.text])).toEqual([
			["error", t("agents.chat.dictation.failure.corrupt")],
		]);
		expect(off()).toBe(false);
	});

	it("returns to idle quietly when a download was cancelled from Settings", async () => {
		const { provider, state } = fakeProvider({ model: "downloading" });
		render(<Composer provider={provider} />);
		await press();
		state.status = { ...state.status, model: "missing", downloadFailure: "model_download_cancelled" };
		await wait(600);
		expect(toasts).toEqual([]);
		expect(line()).toBeUndefined();
		expect(off()).toBe(false);
		expect(screen.getByTestId("draft").textContent).toBe("fix this");
	});

	it("says the microphone could not be used, and goes back to idle", async () => {
		const { provider, state } = fakeProvider();
		state.refuse = "microphone_unavailable";
		render(<Composer provider={provider} />);
		await press();
		expect(toasts.map((toast) => toast.text)).toEqual([t("agents.chat.dictation.failure.microphone")]);
		expect(button()?.getAttribute("aria-pressed")).toBe("false");
	});

	it("adds nothing and says so when no speech was heard", async () => {
		const { provider, state } = fakeProvider();
		state.said = "";
		render(<Composer provider={provider} />);
		await press();
		await press();
		expect(screen.getByTestId("draft").textContent).toBe("fix this");
		expect(toasts.map((toast) => toast.text)).toEqual([t("agents.chat.dictation.heardNothing")]);
	});

	it("closes the microphone when the composer goes away while it listens", async () => {
		const { provider, calls } = fakeProvider();
		const view = render(<Composer provider={provider} />);
		await press();
		view.unmount();
		expect(calls).toEqual(["start", "cancel"]);
	});

	it("closes the microphone when the composer went away while it was opening", async () => {
		const { provider, state, calls } = fakeProvider();
		let open = () => {};
		const slow: DictationProvider = {
			...provider,
			start: (turn) => new Promise((resolve) => (open = () => void provider.start(turn).then(resolve))),
		};
		const view = render(<Composer provider={slow} />);
		await press();
		view.unmount();
		expect(calls).toEqual(["cancel"]);
		// It opened before the app heard of that: closed again.
		open();
		await wait(0);
		expect(calls).toEqual(["cancel", "start", "cancel"]);
		expect(state.status.recording).toBeNull();
	});

	it("says that the microphone is opening, and a second press leaves it", async () => {
		const { provider, calls } = fakeProvider();
		let refuse = (_: unknown) => {};
		const asking: DictationProvider = {
			...provider,
			// The person's answer to the system is still out.
			start: () => new Promise((_, reject) => (refuse = reject)),
		};
		render(<Composer provider={asking} />);
		await press();
		expect(line()).toBe(t("agents.chat.dictation.opening"));
		expect(button()?.getAttribute("aria-label")).toBe(t("common.cancel"));
		await press();
		refuse("not_recording");
		await wait(0);
		expect(calls).toEqual(["cancel"]);
		expect(line()).toBeUndefined();
		expect(toasts).toEqual([]);
	});

	it("closes the microphone when nobody sees the composer any more, also while it opens", async () => {
		const { provider, state, calls } = fakeProvider();
		const view = render(<Composer provider={provider} />);
		await press();
		view.rerender(<Composer provider={provider} onScreen={false} />);
		await wait(0);
		expect(calls).toEqual(["start", "cancel"]);
		expect(button()?.getAttribute("aria-pressed")).toBe("false");

		let open = () => {};
		const slow: DictationProvider = {
			...provider,
			start: (turn) => new Promise((resolve) => (open = () => void provider.start(turn).then(resolve))),
		};
		view.rerender(<Composer provider={slow} />);
		await press();
		view.rerender(<Composer provider={slow} onScreen={false} />);
		open();
		await wait(0);
		expect(calls).toEqual(["start", "cancel", "cancel", "start", "cancel"]);
		expect(state.status.recording).toBeNull();
	});

	it("can be stopped in a composer that takes no message now, and the words wait until it does", async () => {
		const { provider } = fakeProvider();
		const view = render(<Composer provider={provider} />);
		await press();
		view.rerender(<Composer provider={provider} disabled />);
		expect(off()).toBe(false);
		await press();
		expect(screen.getByTestId("draft").textContent).toBe("fix this");
		view.rerender(<Composer provider={provider} />);
		await wait(0);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
	});

	it("hands over what was heard when the recording stops by itself, and says so", async () => {
		const { provider, state, calls } = fakeProvider();
		render(<Composer provider={provider} />);
		await press();
		state.status = { ...state.status, ended: "gone" };
		await wait(150);
		expect(calls).toEqual(["start", "finish"]);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(toasts.map((toast) => [toast.severity, toast.text])).toEqual([
			["error", t("agents.chat.dictation.microphoneStopped")],
		]);

		// The longest one may be is no failure.
		await press();
		state.status = { ...state.status, ended: "full" };
		await wait(150);
		expect(toasts.map((toast) => [toast.severity, toast.text])).toContainEqual([
			"info",
			t("agents.chat.dictation.full"),
		]);
	});

	it("says the recording stopped instead of blaming the microphone when nothing was heard before it ended", async () => {
		const { provider, state, calls } = fakeProvider();
		state.said = "";
		render(<Composer provider={provider} />);
		await press();
		state.status = { ...state.status, ended: "gone" };
		await wait(150);
		expect(calls).toEqual(["start", "finish"]);
		expect(button()?.getAttribute("aria-pressed")).toBe("false");
		expect(toasts.map((toast) => [toast.severity, toast.text])).toEqual([
			["error", t("agents.chat.dictation.failure.stopped")],
		]);
		expect(toasts[0]?.text).not.toBe(t("agents.chat.dictation.failure.microphone"));

		// Pressing the microphone starts a new recording cleanly.
		await press();
		expect(calls).toEqual(["start", "finish", "start"]);
		expect(button()?.getAttribute("aria-pressed")).toBe("true");
	});

	it("goes quiet when the app ended the recording itself", async () => {
		const { provider, state, calls } = fakeProvider();
		render(<Composer provider={provider} />);
		await press();
		state.status = { ...state.status, recording: 8 };
		await wait(150);
		expect(button()?.getAttribute("aria-pressed")).toBe("false");
		expect(calls).toEqual(["start"]);
		expect(toasts).toEqual([]);
	});

	it("offers the words to copy when the composer went away while they were read", async () => {
		const { provider } = fakeProvider();
		let read = () => {};
		const slow: DictationProvider = {
			...provider,
			finish: (turn) => new Promise((resolve) => (read = () => void provider.finish(turn).then(resolve))),
		};
		const view = render(<Composer provider={slow} />);
		await press();
		await press();
		view.unmount();
		read();
		await wait(0);
		expect(toasts.map((toast) => [toast.text, toast.action?.label])).toEqual([
			[t("agents.chat.dictation.composerGone"), t("common.copy")],
		]);
	});

	it("asks to download again at the next press when the model was found damaged", async () => {
		const { provider, state, calls } = fakeProvider();
		render(<Composer provider={{ ...provider, finish: () => Promise.reject("model_missing") }} />);
		await press();
		await press();
		expect(toasts.map((toast) => toast.text)).toEqual([t("agents.chat.dictation.failure.modelGone")]);
		state.status = { ...state.status, model: "missing", recording: null };
		await press();
		await act(async () => {
			fireEvent.click(screen.getByText(t("agents.chat.dictation.download")));
		});
		expect(calls).toEqual(["start", "prepare"]);
	});

	it("says after ten seconds why the reading is slow, where no graphics chip does it", async () => {
		for (const onGraphicsChip of [false, true]) {
			const { provider } = fakeProvider({ onGraphicsChip });
			const view = render(<Composer provider={{ ...provider, finish: () => new Promise(() => {}) }} />);
			await press();
			await press();
			await wait(9_900);
			expect(line()).toBe(t("agents.chat.dictation.reading"));
			await wait(200);
			expect(line()).toBe(t(onGraphicsChip ? "agents.chat.dictation.reading" : "agents.chat.dictation.readingSlowly"));
			view.unmount();
		}
	});

	it.each([[59_707_625, "57 MB"], [190_085_487, "181 MB"]])(
		"offers the CPU model of %i bytes on the first press", async (modelBytes, size) => {
			const { provider, calls } = fakeProvider({ model: "missing", modelBytes, onGraphicsChip: false });
			render(<Composer provider={provider} />);
			await press();
			expect(screen.getByRole("alertdialog").getAttribute("aria-label")).toBe(
				t("agents.chat.dictation.downloadQuestion", { size }),
			);
			expect(calls).toEqual([]);
		},
	);

	const base = { id: "whisper-base-q5_1", bytes: 59_707_625, installed: false };
	const faster = () => screen.queryByRole("button", { name: /Use Whisper Base/ });

	async function slowReading(initial: Partial<DictationStatus> = {}) {
		const previous = currentLang();
		onTestFinished(() => setLang(previous));
		setLang("en");
		const { provider, state, calls } = fakeProvider({ onGraphicsChip: false, fasterModel: base, ...initial });
		const switchModel = vi.fn<NonNullable<DictationProvider["chooseFasterModel"]>>().mockResolvedValue(undefined);
		let finish = () => {};
		render(<Composer provider={{
			...provider,
			chooseFasterModel: switchModel,
			finish: (turn) => new Promise((resolve) => {
				finish = () => void provider.finish(turn).then(resolve);
			}),
		}} />);
		await press();
		await press();
		await wait(9_900);
		expect(faster()).toBeNull();
		await wait(200);
		return { switchModel, state, calls, finish };
	}

	it("downloads the next model once and delivers the words even if the download outlasts them", async () => {
		const { switchModel, state, calls, finish } = await slowReading();
		const action = screen.getByRole("button", { name: "Use Whisper Base (57 MB)" });
		expect(action.getAttribute("type")).toBe("button");
		fireEvent.click(action);
		fireEvent.click(action);
		expect(switchModel).toHaveBeenCalledExactlyOnceWith(state.status.recording, base);
		expect(faster()).toBeNull();
		state.status = { ...state.status, fasterModel: { ...base, downloading: true, receivedBytes: 30_000_000 } };
		await wait(600);
		expect(screen.getByText(t("agents.chat.dictation.downloading", { percent: 50 }))).toBeTruthy();
		expect(faster()).toBeNull();
		finish();
		await wait(0);
		expect(calls).toEqual(["start", "finish"]);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(off()).toBe(false);
	});

	it("switches to an installed model without a size, says when it applies, and never offers a second step in the same reading", async () => {
		const installed = { ...base, installed: true };
		const { state, switchModel, calls, finish } = await slowReading({ fasterModel: installed });
		fireEvent.click(screen.getByRole("button", { name: "Use Whisper Base" }));
		await wait(600);
		expect(switchModel).toHaveBeenCalledExactlyOnceWith(state.status.recording, installed);
		expect(faster()).toBeNull();
		expect(line()).toBe(t("agents.chat.dictation.readingSlowly"));
		expect(screen.getByText("Whisper Base is used from your next dictation.")).toBeTruthy();
		finish();
		await wait(0);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(calls).toEqual(["start", "finish"]);
	});

	it("keeps the reading after a switch error and lets the person retry a failed download", async () => {
		const { switchModel, state, finish } = await slowReading();
		switchModel.mockRejectedValueOnce("download_in_progress");
		fireEvent.click(faster()!);
		await wait(0);
		expect(screen.getByRole("alert").textContent).toContain(t("agents.chat.dictation.failure.downloadInProgress"));
		fireEvent.click(faster()!);
		state.status = { ...state.status, fasterModel: { ...base, downloading: true, receivedBytes: 1 } };
		await wait(600);
		expect(screen.queryByRole("alert")).toBeNull();
		state.status = { ...state.status, fasterModel: { ...base, downloadFailure: "model_corrupt" } };
		await wait(600);
		expect(screen.getByRole("alert").textContent).toContain(t("agents.chat.dictation.failure.corrupt"));
		expect(faster()).toBeTruthy();
		expect(off()).toBe(true);
		finish();
		await wait(0);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("ignores a late switch error after the transcript has arrived", async () => {
		const { switchModel, finish } = await slowReading();
		let reject = () => {};
		switchModel.mockImplementationOnce(() => new Promise((_, fail) => {
			reject = () => fail("model_download_failed");
		}));
		fireEvent.click(faster()!);
		await wait(600);
		expect(faster()).toBeNull();
		finish();
		await wait(0);
		reject();
		await wait(600);
		expect(screen.getByTestId("draft").textContent).toBe("fix this 안녕하세요 hello");
		expect(line()).toBeUndefined();
		expect(screen.queryByRole("alert")).toBeNull();
		expect(toasts).toEqual([]);
		expect(off()).toBe(false);
	});

	it("stops polling the reading and says when the faster model applies once its download finishes", async () => {
		const { provider, state } = fakeProvider({ onGraphicsChip: false, fasterModel: base });
		const status = vi.fn(provider.status);
		render(<Composer provider={{
			...provider, status,
			chooseFasterModel: async () => {
				state.status = { ...state.status, fasterModel: { ...base, downloading: true } };
			},
			finish: () => new Promise(() => {}),
		}} />);
		await press();
		await press();
		await wait(10_100);
		fireEvent.click(screen.getByRole("button", {
			name: t("agents.chat.dictation.downloadFaster", { model: "Whisper Base", size: "57 MB" }),
		}));
		await wait(0);
		expect(status).toHaveBeenLastCalledWith(state.status.recording);
		state.status = { ...state.status, fasterModel: null };
		await wait(600);
		expect(line()).toBe(t("agents.chat.dictation.readingSlowly"));
		expect(screen.getByText(t("agents.chat.dictation.fasterSelected", { model: "Whisper Base" }))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.chat.dictation.useFaster", { model: "Whisper Base" }) })).toBeNull();
		status.mockClear();
		await wait(2_000);
		expect(status).not.toHaveBeenCalled();
	});

	it("keeps polling when another download hides the offer and shows it once that download ends", async () => {
		const { state } = await slowReading({ fasterModel: null });
		expect(faster()).toBeNull();
		await wait(1_200);
		state.status = { ...state.status, fasterModel: base };
		await wait(600);
		expect(screen.getByRole("button", { name: "Use Whisper Base (57 MB)" })).toBeTruthy();
	});

	it("does not show an earlier download failure beside a fresh offer before the person presses it", async () => {
		await slowReading({ fasterModel: { ...base, downloadFailure: "model_corrupt" } });
		expect(screen.getByRole("button", { name: "Use Whisper Base (57 MB)" })).toBeTruthy();
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("offers no smaller model at Base or on a graphics chip", async () => {
		await slowReading({ fasterModel: null });
		expect(line()).toBe(t("agents.chat.dictation.readingSlowly"));
		expect(faster()).toBeNull();
		cleanup();
		await slowReading({ onGraphicsChip: true });
		expect(faster()).toBeNull();
	});

	it("stays out of another composer's recording", async () => {
		const { provider, state } = fakeProvider();
		state.refuse = "already_recording";
		render(<Composer provider={provider} />);
		await press();
		expect(toasts).toEqual([]);
		expect(button()?.getAttribute("aria-pressed")).toBe("false");
	});

	it("is not there where the app cannot dictate, and is off in a composer that takes no message", () => {
		const { provider } = fakeProvider();
		const view = render(<Composer provider={{ ...provider, available: () => false }} />);
		expect(button()).toBeNull();
		view.unmount();
		render(<Composer provider={provider} disabled />);
		expect(off()).toBe(true);
	});
});
