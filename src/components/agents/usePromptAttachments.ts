import { type Dispatch, type SetStateAction, useEffect, useRef, useState } from "react";
import { broughtFiles } from "@/components/files/broughtFiles";
import {
	type DroppedFilePayload,
	describeExternalFileDropError,
	draftFilesToAdd,
	prepareDroppedFilePayloads,
} from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";

/** Own the capture lifetime of files pasted or dropped on a prompt
 * (broughtFiles): each is read into the draft's files while its scope
 * lasts. Words pasted stay the field's. Callers own draft text, files and
 * submission. */
export function usePromptAttachments({
	attachments,
	setAttachments,
	scope,
	unavailable,
	onError,
	onAttach,
	onReadyToSubmit,
}: {
	attachments: DroppedFilePayload[];
	setAttachments: Dispatch<SetStateAction<DroppedFilePayload[]>>;
	scope: string | null;
	unavailable?: string;
	onError: (error: string) => void;
	onAttach?: () => void;
	onReadyToSubmit?: () => void;
}) {
	const capture = useRef<{ pending: number; submitRequested: boolean } | null>(null);
	// The draft's files as of the latest render or add: a capture that
	// settles after another one checks against both.
	const latest = useRef(attachments);
	latest.current = attachments;
	const [, settle] = useState(0);
	useEffect(() => {
		capture.current = scope === null ? null : { pending: 0, submitRequested: false };
		return () => {
			capture.current = null;
		};
	}, [scope, unavailable]);
	useEffect(() => {
		const ticket = capture.current;
		if (ticket?.submitRequested && ticket.pending === 0) {
			ticket.submitRequested = false;
			onReadyToSubmit?.();
		}
	});
	function take(files: readonly File[]) {
		if (unavailable) onError(unavailable);
		const ticket = capture.current;
		if (!ticket || unavailable) return;
		ticket.pending++;
		void prepareDroppedFilePayloads(files).then(
			(payloads) => {
				if (capture.current !== ticket) return;
				add(payloads);
				ticket.pending--;
				settle((current) => current + 1);
			},
			(error) => {
				if (capture.current !== ticket) return;
				ticket.submitRequested = false;
				ticket.pending--;
				onError(describeExternalFileDropError(error, t));
				settle((current) => current + 1);
			},
		);
	}
	function add(files: DroppedFilePayload[]) {
		if (!files.length) return;
		let added: DroppedFilePayload[];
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
		// Resume from the next committed draft, after capture updates are visible.
		deferSubmit() {
			const ticket = capture.current;
			if (!ticket?.pending) return false;
			ticket.submitRequested = true;
			return true;
		},
		clear() {
			capture.current = scope === null ? null : { pending: 0, submitRequested: false };
			setAttachments([]);
		},
		remove(index: number) {
			setAttachments((current) => current.filter((_, at) => at !== index));
		},
		inputProps: broughtFiles<HTMLTextAreaElement>(take),
	};
}
