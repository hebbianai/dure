// The composer's dictation wiring: which step dictation is at, and the
// calls that move it on. What reads the speech is the provider's business.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
	type DictationProvider,
	type DictationStatus,
	nativeDictation,
} from "@/lib/dictation/dictationProvider";
import { dictationModelMeta, dictationModelSettingError } from "@/lib/dictation/dictationModels";
import { dictationFailure } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { showErrorToast, showToast } from "@/lib/toast";

/** `asking`: the model is missing and the person is asked before anything
 * is fetched. `reading`: the recording is over and is being turned to text. */
type DictationPhase = "idle" | "asking" | "downloading" | "opening" | "listening" | "reading";

/** How often the meter reads the microphone, and the download its progress. */
const LEVEL_POLL_MS = 120;
const DOWNLOAD_POLL_MS = 500;
/** Two sentences for somebody who was talking a moment ago. */
const FULL_NOTICE_MS = 8_000;
/** A reading that takes longer than this says why. */
const SLOW_READING_MS = 10_000;

export interface Dictation {
	available: boolean;
	/** Starting needs an editable draft. An open microphone can always be stopped. */
	canToggle: boolean;
	phase: DictationPhase;
	/** The microphone is this composer's, open or still opening. */
	open: boolean;
	/** Escape ends what is going on: the microphone, or the reading. */
	cancellable: boolean;
	/** The reading takes long, because no graphics chip does it. */
	slow: boolean;
	/** Changes only the model for future recordings. */
	chooseFasterModel?(): void;
	/** Model name applied for the next dictation after the slow-reading button was used. */
	selectedFasterModel?: string;
	fasterError?: string;
	/** The last status read, while downloading, listening or reading. */
	status: DictationStatus | null;
	/** Starts dictating, or stops and hands over what was said. A microphone
	 * that is still opening it closes. */
	toggle(): void;
	/** Start now, discarding this turn unless the mouse releases inside. */
	startOnPress?(releasedInside: Promise<boolean>): void;
	/** Fetches the model the person was asked about. */
	download(): void;
	/** Leaves the question unanswered, or throws the recording away, also while
	 * it is read. */
	cancel(): void;
}

export function useDictation({
	onText,
	onScreen = true,
	locked = false,
	provider = nativeDictation,
}: {
	/** Receives the final text once, including a successful reading of silence. */
	onText(text: string): void;
	/** A composer nobody sees listens to nobody. */
	onScreen?: boolean;
	/** The draft takes no words now; what was said waits until it does. */
	locked?: boolean;
	provider?: DictationProvider;
}): Dictation {
	const [phase, setPhase] = useState<DictationPhase>("idle");
	const [pressing, setPressing] = useState(false);
	const [status, setStatus] = useState<DictationStatus | null>(null);
	const [held, setHeld] = useState<string>();
	const [slow, setSlow] = useState(false);
	const [choice, setChoice] = useState<
		| { kind: "pending" }
		| { kind: "downloading"; modelId: string }
		| { kind: "selected"; modelId: string }
		| { kind: "error"; error: string }
	>();
	const [sawFasterDownload, setSawFasterDownload] = useState(false);
	const downloadingFasterId = useRef<string | null>(null);
	const readingTurn = useRef(0);
	const current = useRef(phase);
	current.current = phase;
	const waiting = useRef(held);
	waiting.current = held;
	const deliver = useRef(onText);
	deliver.current = onText;
	const seen = useRef(onScreen);
	seen.current = onScreen;
	/** The recording this composer has to close, or 0. The app is told its
	 * number before the microphone opens. */
	const turn = useRef(0);
	/** Leaves the recording that is being read. */
	const leave = useRef<(() => void) | null>(null);
	// A cancelled start can finish after the next turn has begun.
	const moving = useRef<(() => Promise<void>) | null>(null);
	const gone = useRef(false);

	const failed = useCallback((code: unknown) => {
		setPhase("idle");
		const { text, action } = dictationFailure(code);
		showErrorToast(text, { action });
	}, []);

	/** Closes the microphone and throws away what it heard. */
	const release = useCallback(() => {
		const open = turn.current;
		if (!open) return;
		turn.current = 0;
		moving.current = null;
		setPressing(false);
		setPhase("idle");
		void provider.cancel(open).catch(() => undefined);
	}, [provider]);

	const run = useCallback(
		(step: () => Promise<void>) => {
			if (moving.current) return;
			moving.current = step;
			step()
				.catch((code) => {
					if (moving.current !== step) return;
					turn.current = 0;
					// Another composer is dictating, or the app ended this recording
					// itself: neither is a failure to tell.
					if (code === "already_recording" || code === "not_recording") setPhase("idle");
					else failed(code);
				})
				.finally(() => {
					if (moving.current === step) moving.current = null;
				});
		},
		[failed],
	);

	const finish = useCallback(
		async (cut: DictationStatus["ended"]) => {
			const said = turn.current;
			turn.current = 0;
			readingTurn.current = said;
			downloadingFasterId.current = null;
			setChoice(undefined);
			setSawFasterDownload(false);
			setPhase("reading");
			// The app may need a while to stop; the composer is free at once.
			const left = new Promise<null>((resolve) => {
				leave.current = () => {
					resolve(null);
					void provider.cancel(said).catch(() => undefined);
				};
			});
			const read = await Promise.race([provider.finish(said), left]).finally(() => {
				leave.current = null;
				readingTurn.current = 0;
			});
			setPhase("idle");
			if (!read) return;
			const { text } = read;
			if (!text.trim()) {
				if (cut === "gone") failed("recording_failed");
				else {
					showToast(t("agents.chat.dictation.heardNothing"));
					if (!gone.current) setHeld("");
				}
				return;
			}
			if (gone.current) offerCopy(text);
			else setHeld(text.trim());
			if (cut === "full") showToast(t("agents.chat.dictation.full"), FULL_NOTICE_MS);
			else if (cut) showErrorToast(t("agents.chat.dictation.microphoneStopped"));
		},
		[provider, failed],
	);

	const toggle = useCallback((press?: Promise<boolean>) => {
		if (current.current === "opening" || pressing) return release();
		run(async () => {
			if (current.current === "listening") return finish(null);
			if (current.current !== "idle") return;
			if (gone.current || !seen.current) return;
			const opening = newTurn();
			turn.current = opening;
			if (press) {
				setPressing(true);
				void press.then((inside) => {
					if (turn.current !== opening) return;
					if (inside) setPressing(false);
					else release();
				});
			}
			setStatus(null);
			setPhase("opening");
			try {
				// Start checks the active model before opening the device. A separate
				// status round trip here would cost the beginning of the recording.
				await provider.start(opening);
			} catch (error) {
				// A drag off should leave neither a question nor an error.
				if (press) await press;
				if (turn.current !== opening) return;
				if (error !== "model_missing") throw error;
				const read = await provider.status();
				if (turn.current !== opening) return;
				turn.current = 0;
				setStatus(read);
				// A download that just finished still needs a fresh press.
				return setPhase(read.model === "missing" ? "asking" : read.model === "downloading" ? "downloading" : "idle");
			}
			if (turn.current === opening) setPhase("listening");
			// Released meanwhile, and perhaps before the app had heard of it.
			else await provider.cancel(opening);
		});
	}, [provider, run, finish, release, pressing]);

	useLayoutEffect(() => {
		if (held === undefined || locked) return;
		setHeld(undefined);
		deliver.current(held);
	}, [held, locked]);

	const download = useCallback(() => {
		provider.prepare().then(() => setPhase("downloading"), failed);
	}, [provider, failed]);

	const cancel = useCallback(() => {
		setHeld(undefined);
		if (current.current === "asking") setPhase("idle");
		leave.current?.();
		release();
	}, [release]);

	useEffect(() => {
		if (!onScreen) release();
	}, [onScreen, release]);

	const onGraphicsChip = status?.onGraphicsChip ?? true;
	useEffect(() => {
		if (phase !== "reading" || onGraphicsChip) return;
		const timer = setTimeout(() => setSlow(true), SLOW_READING_MS);
		return () => {
			clearTimeout(timer);
			setSlow(false);
		};
	}, [phase, onGraphicsChip]);

	// Let finish keep delivering this turn. Only the next recording uses the
	// new model, even if its download finishes before this reading does.
	const faster = phase === "reading" && slow ? status?.fasterModel : undefined;
	const changing = choice?.kind === "pending" || choice?.kind === "selected";
	const select = !changing && !faster?.downloading && provider.chooseFasterModel;
	const rawFasterError =
		choice?.kind === "error"
			? choice.error
			: sawFasterDownload
				? faster?.downloadFailure
				: undefined;
	const fasterError = rawFasterError && rawFasterError !== "model_download_cancelled" ? rawFasterError : undefined;
	const selectedFasterModel =
		phase === "reading" && slow && choice?.kind === "selected"
			? dictationModelMeta(choice.modelId).name
			: undefined;

	async function chooseFasterModel() {
		const id = readingTurn.current;
		if (!id || !faster || !select) return;
		setChoice({ kind: "pending" });
		try {
			await select(id, faster);
			if (readingTurn.current !== id) return;
			if (faster.installed) {
				downloadingFasterId.current = null;
				return setChoice({ kind: "selected", modelId: faster.id });
			}
			downloadingFasterId.current = faster.id;
			setSawFasterDownload(true);
			setStatus((last) => last && {
				...last,
				fasterModel: { ...faster, downloading: true, receivedBytes: 0, downloadFailure: null },
			});
			setChoice({ kind: "downloading", modelId: faster.id });
		} catch (code) {
			if (readingTurn.current === id) {
				downloadingFasterId.current = null;
				setChoice({ kind: "error", error: typeof code === "string" ? code : "model_download_failed" });
			}
		}
	}

	useEffect(() => {
		// Show Listening immediately, but don't preview or finish a turn
		// the person can still discard by dragging off the button.
		if (pressing) return;
		const followReading = phase === "reading" && slow && provider.chooseFasterModel && !changing;
		if (phase !== "downloading" && phase !== "listening" && !followReading) return;
		let live = true;
		let pending = false;
		const read = async () => {
			if (pending) return;
			pending = true;
			const next = await provider.status(followReading ? readingTurn.current : turn.current || undefined).catch(() => null);
			pending = false;
			// Its words may be on their way to being read since this was asked.
			if (!live || !next || (phase === "listening" && !turn.current)) return;
			setStatus(next);
			if (phase === "reading") {
				if (next.fasterModel?.downloading) setSawFasterDownload(true);
				const requested = downloadingFasterId.current;
				if (requested) {
					if (next.fasterModel?.downloadFailure) {
						downloadingFasterId.current = null;
						setChoice(undefined);
					} else if (!next.fasterModel || (next.fasterModel.id !== requested && !next.fasterModel.downloading)) {
						downloadingFasterId.current = null;
						setChoice({ kind: "selected", modelId: requested });
						clearInterval(timer);
						return;
					}
				}
				return;
			}
			if (phase === "listening") {
				// Stopped from somewhere else: there is nothing left to hand over.
				if (next.recording !== turn.current) {
					turn.current = 0;
					setPhase("idle");
				} else if (next.ended) {
					const why = next.ended;
					run(() => finish(why));
				}
			} else if (next.model === "ready") {
				setPhase("idle");
				// Each composer that waits hears of it, and one of them is enough.
				if (seen.current) showToast(t("agents.chat.dictation.ready"));
			} else if (next.model === "missing") {
				if (next.downloadFailure === "model_download_cancelled") setPhase("idle");
				else if (seen.current) failed(next.downloadFailure ?? "model_download_failed");
				else setPhase("idle");
			}
		};
		const timer = setInterval(read, phase === "listening" ? LEVEL_POLL_MS : DOWNLOAD_POLL_MS);
		void read();
		return () => {
			live = false;
			clearInterval(timer);
		};
	}, [phase, provider, failed, run, finish, slow, changing, pressing]);

	// A composer that goes away while it listens leaves no microphone open.
	useEffect(() => {
		gone.current = false;
		return () => {
			gone.current = true;
			release();
			if (waiting.current) offerCopy(waiting.current);
		};
	}, [release]);

	const open = phase === "opening" || phase === "listening";
	const cancellable = open || phase === "reading" || held !== undefined;
	const available = provider.available();
	const canToggle = available && (open || (!locked && phase === "idle" && held === undefined));
	return {
		available, canToggle, phase: held !== undefined ? "reading" : phase,
		open, cancellable, slow, status, toggle: () => toggle(), download, cancel,
		// Read mayPrompt at press time. A successful start in another
		// composer can clear it without re-rendering this one.
		get startOnPress() {
			return canToggle && !open && !provider.mayPrompt ? toggle : undefined;
		},
		chooseFasterModel: faster && select ? chooseFasterModel : undefined,
		selectedFasterModel,
		fasterError: faster && !changing && fasterError ? dictationModelSettingError(fasterError) : undefined,
	};
}

/** Its own among all composers of all windows. */
function newTurn(): number {
	return 1 + Math.floor(Math.random() * (Number.MAX_SAFE_INTEGER - 1));
}

/** The composer is gone and its draft may have changed since, so the words go
 * to the person instead. */
function offerCopy(said: string) {
	const text = said.trim();
	showErrorToast(t("agents.chat.dictation.composerGone"), {
		action: { label: t("common.copy"), run: () => void copyTextToClipboard(text) },
	});
}
