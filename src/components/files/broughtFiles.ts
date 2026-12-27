import type { ClipboardEvent, DragEvent } from "react";
import { isExternalFileDrag, pastedFiles } from "@/lib/files/externalFileDrop";

/** What a field does with files pasted or dropped on it: `onFiles` gets
 * them, the ones `pastedFiles` says a paste brings. Never the window, which
 * would open one in place of the app. A drop moves keyboard focus to the
 * field, so the next Enter sends from it. */
export function broughtFiles<Field extends HTMLElement>(onFiles: (files: readonly File[]) => void) {
	return {
		onPaste(event: ClipboardEvent<Field>) {
			const files = pastedFiles(event.clipboardData);
			if (files.length === 0) return;
			event.preventDefault();
			onFiles(files);
		},
		onDragOver(event: DragEvent<Field>) {
			if (isExternalFileDrag(event.dataTransfer)) event.preventDefault();
		},
		onDrop(event: DragEvent<Field>) {
			if (!isExternalFileDrag(event.dataTransfer)) return;
			event.preventDefault();
			// A drop never moves keyboard focus, so without this the next
			// Enter goes nowhere until the person clicks back into the field.
			event.currentTarget.focus();
			onFiles([...event.dataTransfer.files]);
		},
	};
}
