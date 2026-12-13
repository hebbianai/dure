import type { ClipboardEvent, DragEvent } from "react";
import { isExternalFileDrag } from "@/lib/files/externalFileDrop";

/** What a field does with files pasted or dropped on it: `onFiles` gets
 * them. Never the window, which would open one in place of the app. Words
 * copied together with a picture of them (a cell, a web page) are only
 * words. */
export function broughtFiles<Field extends HTMLElement>(onFiles: (files: readonly File[]) => void) {
	return {
		onPaste(event: ClipboardEvent<Field>) {
			const { files, types } = event.clipboardData;
			if (files.length === 0 || types.includes("text/plain")) return;
			event.preventDefault();
			onFiles([...files]);
		},
		onDragOver(event: DragEvent<Field>) {
			if (isExternalFileDrag(event.dataTransfer)) event.preventDefault();
		},
		onDrop(event: DragEvent<Field>) {
			if (!isExternalFileDrag(event.dataTransfer)) return;
			event.preventDefault();
			onFiles([...event.dataTransfer.files]);
		},
	};
}
