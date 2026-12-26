// The composer's dictation wiring: which step dictation is at, and the
// calls that move it on. What reads the speech is the provider's business.
import { useCallback, useEffect, useRef, useState } from "react";
import {
	type DictationProvider,
	type DictationStatus,
	nativeDictation,
} from "@/lib/dictation/dictationProvider";
import { dictationFailure } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";
import { showErrorToast, showToast } from "@/lib/toast";

/** `asking`: the model is missing and the person is asked before anything
 * is fetched. `reading`: the recording is over and is being turned to text. */
type DictationPhase = "idle" | "asking" | "downloading" | "listening" | "reading";

/** How often the meter reads the microphone, and the download its progress. */
const LEVEL_POLL_MS = 120;
const DOWNLOAD_POLL_MS = 500;

export interface Dictation {
	available: boolean;
	phase: DictationPhase;
	/** The last status read, while downloading or listening. */
	status: DictationStatus | null;
	/** Starts dictating, or stops and hands over what was said. */
	toggle(): void;
	/** Fetches the model the person was asked about. */
	download(): void;
	/** Leaves the question unanswered, or throws the recording away. */
	cancel(): void;
}

export function useDictation({
	onText,
	provider = nativeDictation,
}: {
	/** Receives what was said, once, when there was something. */
	onText(text: string): void;
	provider?: DictationProvider;
}): Dictation {
	const [phase, setPhase] = useState<DictationPhase>("idle");
	const [status, setStatus] = useState<DictationStatus | null>(null);
	const current = useRef(phase);
	current.current = phase;
	const deliver = useRef(onText);
	deliver.current = onText;
	// A second press while the first is still on its way does nothing.
	const moving = useRef(false);
	const gone = useRef(false);

	const failed = useCallback((code: unknown) => {
		setPhase("idle");
		const { text, action } = dictationFailure(code);
		showErrorToast(text, { action });
	}, []);

	const toggle = useCallback(() => {
		if (moving.current) return;
		const step = async () => {
			if (current.current === "idle") {
				const read = await provider.status();
				setStatus(read);
				if (read.model === "missing") return setPhase("asking");
				if (read.model === "downloading") return setPhase("downloading");
				await provider.start();
				// The composer went away while the microphone was opening.
				if (gone.current) return provider.cancel();
				setPhase("listening");
			} else if (current.current === "listening") {
				setPhase("reading");
				const { text } = await provider.finish();
				setPhase("idle");
				if (text.trim()) deliver.current(text);
				else showToast(t("agents.chat.dictation.heardNothing"));
			}
		};
		moving.current = true;
		step()
			// Another composer is dictating: its recording is not this one's.
			.catch((code) => (code === "already_recording" ? undefined : failed(code)))
			.finally(() => {
				moving.current = false;
			});
	}, [provider, failed]);

	const download = useCallback(() => {
		provider.prepare().then(() => setPhase("downloading"), failed);
	}, [provider, failed]);

	const cancel = useCallback(() => {
		if (current.current === "listening") void provider.cancel().catch(() => undefined);
		if (current.current === "listening" || current.current === "asking") setPhase("idle");
	}, [provider]);

	useEffect(() => {
		if (phase !== "downloading" && phase !== "listening") return;
		let live = true;
		const read = async () => {
			const next = await provider.status().catch(() => null);
			if (!live || !next) return;
			setStatus(next);
			if (phase === "listening") {
				// Stopped from somewhere else: there is nothing left to hand over.
				if (!next.recording) setPhase("idle");
			} else if (next.model === "ready") {
				setPhase("idle");
				showToast(t("agents.chat.dictation.ready"));
			} else if (next.model === "missing") {
				failed(next.downloadFailure ?? "model_download_failed");
			}
		};
		void read();
		const timer = setInterval(read, phase === "listening" ? LEVEL_POLL_MS : DOWNLOAD_POLL_MS);
		return () => {
			live = false;
			clearInterval(timer);
		};
	}, [phase, provider, failed]);

	// A composer that goes away while it listens leaves no microphone open.
	useEffect(() => {
		gone.current = false;
		return () => {
			gone.current = true;
			if (current.current === "listening") void provider.cancel().catch(() => undefined);
		};
	}, [provider]);

	return { available: provider.available(), phase, status, toggle, download, cancel };
}
