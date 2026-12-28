// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposerDictationButton, ChatComposerDictationLine } from "@/components/agents/chat/ChatComposerDictation";
import { useDictation } from "@/components/agents/chat/useDictation";
import type { DictationProvider, DictationStatus, MicrophonePhase } from "@/lib/dictation/dictationProvider";
import { withDictation } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";
import { dismissToast, subscribeToast, type ToastItem } from "@/lib/toast";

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
	onMicrophone,
}: {
	provider: DictationProvider;
	disabled?: boolean;
	onScreen?: boolean;
	onMicrophone?(phase: MicrophonePhase): void;
}) {
	const [draft, setDraft] = useState("fix this");
	const dictation = useDictation({
		provider,
		onScreen,
		onMicrophone,
		locked: disabled,
		onText: (said) => setDraft((now) => withDictation(now, said)),
	});
	return (
		<div>
			<ChatComposerDictationLine dictation={dictation} />
			<output data-testid="draft">{draft}</output>
			<ChatComposerDictationButton dictation={dictation} disabled={disabled} />
		</div>
	);
}

const button = () => document.querySelector<HTMLButtonElement>('[data-slot="chat-composer-dictation"]');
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

	it("reports microphone opening, listening, and idle across finish, cancel, error, external stop, and unmount (#4878)", async () => {
		// Normal start + finish.
		const phases: MicrophonePhase[] = [];
		const normal = fakeProvider();
		const view = render(<Composer provider={normal.provider} onMicrophone={(phase) => phases.push(phase)} />);
		await press();
		await press();
		expect(phases).toEqual(["opening", "listening", "idle"]);
		view.unmount();

		// Start rejection.
		phases.length = 0;
		const refused = fakeProvider();
		refused.state.refuse = "microphone_not_allowed";
		const refusedView = render(<Composer provider={refused.provider} onMicrophone={(phase) => phases.push(phase)} />);
		await press();
		expect(phases).toEqual(["opening", "idle"]);
		refusedView.unmount();

		// Cancel during opening via second click.
		phases.length = 0;
		const cancelling = fakeProvider();
		let openGate = () => {};
		const slow: DictationProvider = {
			...cancelling.provider,
			start: (turn) => new Promise((resolve) => (openGate = () => void cancelling.provider.start(turn).then(resolve))),
		};
		const cancelView = render(<Composer provider={slow} onMicrophone={(phase) => phases.push(phase)} />);
		await press();
		expect(phases).toEqual(["opening"]);
		await press();
		expect(phases).toEqual(["opening", "idle"]);
		openGate();
		await wait(0);
		expect(phases).toEqual(["opening", "idle"]);
		cancelView.unmount();

		// External stop while listening.
		phases.length = 0;
		const external = fakeProvider();
		const externalView = render(<Composer provider={external.provider} onMicrophone={(phase) => phases.push(phase)} />);
		await press();
		expect(phases).toEqual(["opening", "listening"]);
		external.state.status = { ...external.state.status, recording: null };
		await wait(150);
		expect(phases).toEqual(["opening", "listening", "idle"]);
		externalView.unmount();

		// Unmount while opening.
		phases.length = 0;
		const unmounting = fakeProvider();
		const pending: DictationProvider = {
			...unmounting.provider,
			start: () => new Promise(() => {}),
		};
		const unmountView = render(<Composer provider={pending} onMicrophone={(phase) => phases.push(phase)} />);
		await press();
		unmountView.unmount();
		expect(phases).toEqual(["opening", "idle"]);
	});
});
