import type { ClipboardEvent, DragEvent } from "react";
import {
	isExternalFileDrag,
	needsNativeClipboardFiles,
	pastedFiles,
} from "@/lib/files/externalFileDrop";

/** What a field does with files pasted or dropped on it: `onFiles` gets
 * them, the ones `pastedFiles` says a paste brings. Never the window, which
 * would open one in place of the app. A drop moves keyboard focus to the
 * field, so the next Enter sends from it. On Linux WebKitGTK, copied files
 * and screenshots are hidden from `clipboardData.files`, so `onNativePaste`
 * lets the lifecycle-owning caller read them via `readClipboardFiles`. */
export function broughtFiles<Field extends HTMLElement>(
	onFiles: (files: readonly File[]) => void,
	onNativePaste?: () => void,
) {
	return {
		onPaste(event: ClipboardEvent<Field>) {
			const files = pastedFiles(event.clipboardData);
			if (files.length > 0) {
				event.preventDefault();
				onFiles(files);
				return;
			}
			if (onNativePaste && needsNativeClipboardFiles(event.clipboardData)) {
				event.preventDefault();
				onNativePaste();
			}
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
