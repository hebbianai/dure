import { type Dispatch, type SetStateAction, useEffect, useRef, useState } from "react";
import { broughtFiles } from "@/components/files/broughtFiles";
import {
	type DraftFile,
	type DroppedFilePayload,
	describeExternalFileDropError,
	draftFileBytes,
	draftFilesToAdd,
	externalFileDropErrorFromNative,
	mediaTypeForFileName,
	prepareDroppedFilePayloads,
} from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import { readClipboardFiles } from "@/lib/ipc";

/** Own the capture lifetime of files picked, pasted or dropped on a prompt
 * (broughtFiles): each is read into the draft's files while its scope
 * lasts, so the draft holds a copy and never the system's file. Words
 * pasted stay the field's. Callers own draft text, files and submission;
 * `keep` says what the draft holds of a file read in, where that is more
 * than its payload. */
export function usePromptAttachments<Kept extends DraftFile = DroppedFilePayload>({
	attachments,
	setAttachments,
	scope,
	submitTarget,
	unavailable,
	onError,
	onAttach,
	onReadyToSubmit,
	accepts,
	keep = (payload) => payload as Kept,
}: {
	attachments: Kept[];
	setAttachments: Dispatch<SetStateAction<Kept[]>>;
	scope: string | null;
	/** A new destination keeps the draft and files, but needs a fresh Send. */
	submitTarget?: string;
	unavailable?: string;
	onError: (error: string) => void;
	onAttach?: () => void;
	onReadyToSubmit?: () => void;
	/** Whether the draft still takes a file read just now. Not said: it does. */
	accepts?: () => boolean;
	keep?: (
		payload: DroppedFilePayload,
		file: { readonly type: string; readonly size: number },
	) => Kept;
}) {
	const capture = useRef<{ pending: number; submitRequested: boolean } | null>(null);
	const lifecycle = useRef(0);
	// The draft's files as of the latest render or add: a capture that
	// settles after another one checks against both.
	const latest = useRef(attachments);
	latest.current = attachments;
	const [, settle] = useState(0);
	useEffect(() => {
		lifecycle.current++;
		capture.current = scope === null ? null : { pending: 0, submitRequested: false };
		return () => {
			lifecycle.current++;
			capture.current = null;
		};
	}, [scope, unavailable]);
	useEffect(() => {
		if (capture.current) capture.current.submitRequested = false;
	}, [submitTarget]);
	useEffect(() => {
		const ticket = capture.current;
		if (ticket?.submitRequested && ticket.pending === 0) {
			ticket.submitRequested = false;
			onReadyToSubmit?.();
		}
	});
	// All the inputs to one Send share a ticket. A failed read cancels
	// that Send even when another input (a picture, speech) finishes last.
	function pendingRead(ticket: NonNullable<typeof capture.current>) {
		ticket.pending++;
		if (ticket.pending === 1) settle((current) => current + 1);
		return (ok: boolean) => {
			if (capture.current !== ticket) return;
			if (!ok) ticket.submitRequested = false;
			ticket.pending--;
			settle((current) => current + 1);
		};
	}
	function take(files: readonly File[]) {
		if (unavailable) onError(unavailable);
		const ticket = capture.current;
		if (!ticket || unavailable) return;
		const done = pendingRead(ticket);
		void prepareDroppedFilePayloads(files).then(
			(payloads) => {
				if (capture.current !== ticket) return;
				add(payloads.map((payload, at) => keep(payload, files[at] as File)));
				done(true);
			},
			(error) => {
				if (capture.current !== ticket) return;
				done(false);
				onError(describeExternalFileDropError(error, t));
			},
		);
	}
	function takeNativePaste() {
		if (unavailable) {
			const token = lifecycle.current;
			void readClipboardFiles().then(
				(payloads) => {
					if (lifecycle.current === token && payloads.length > 0) onError(unavailable);
				},
				() => {
					if (lifecycle.current === token) onError(unavailable);
				},
			);
			return;
		}
		const ticket = capture.current;
		if (!ticket) return;
		const done = pendingRead(ticket);
		void readClipboardFiles().then(
			(payloads) => {
				if (capture.current !== ticket) return;
				if (payloads.length > 0) {
					add(
						payloads.map((payload) =>
							keep(payload, {
								type: mediaTypeForFileName(payload.fileName),
								size: draftFileBytes(payload),
							}),
						),
					);
				}
				done(true);
			},
			(error) => {
				if (capture.current !== ticket) return;
				done(false);
				onError(describeExternalFileDropError(externalFileDropErrorFromNative(error), t));
			},
		);
	}
	function add(files: Kept[]) {
		if (!files.length || accepts?.() === false) return;
		let added: Kept[];
		try {
			added = draftFilesToAdd(latest.current, files);
		} catch (error) {
			if (capture.current) capture.current.submitRequested = false;
			onError(describeExternalFileDropError(error, t));
			return;
		}
		latest.current = [...latest.current, ...added];
		onAttach?.();
		setAttachments((current) => [...current, ...added]);
	}
	return {
		attachments,
		pending: Boolean(capture.current?.pending),
		// Resume from the next committed draft, after capture updates are visible.
		deferSubmit() {
			const ticket = capture.current;
			if (!ticket?.pending) return false;
			ticket.submitRequested = true;
			return true;
		},
		/** A Send that also waits for the last spoken words. */
		holdSubmit() {
			const ticket = capture.current;
			if (!ticket) return;
			ticket.submitRequested = true;
			return pendingRead(ticket);
		},
		/** Whether a Send still waits for an input on its way. */
		submitHeld: () => capture.current?.submitRequested === true,
		clear() {
			capture.current = scope === null ? null : { pending: 0, submitRequested: false };
			setAttachments([]);
		},
		remove(index: number) {
			setAttachments((current) => current.filter((_, at) => at !== index));
		},
		/** Files brought some other way than to the field: its file picker, or
		 * a drop elsewhere on the conversation. */
		take,
		/** Files the caller reads itself, such as a picture it takes: on their
		 * way while it does, so a Send asked for meanwhile waits for them as
		 * for files read in, and they join the draft the same way. `null`:
		 * the reading came to nothing, and that Send does not go; the caller
		 * says why. Over once they are in the draft, or were left out. */
		takeRead(reading: Promise<Kept[] | null>): Promise<void> {
			if (unavailable) onError(unavailable);
			const ticket = capture.current;
			if (!ticket || unavailable) return Promise.resolve();
			const done = pendingRead(ticket);
			const settled = (files: Kept[] | null) => {
				if (capture.current !== ticket) return;
				if (files) add(files);
				done(files !== null);
			};
			return reading.then(settled, () => settled(null));
		},
		inputProps: broughtFiles<HTMLTextAreaElement>(take, takeNativePaste),
	};
}
