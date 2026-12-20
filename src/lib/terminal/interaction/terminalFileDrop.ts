// External files dropped on a terminal pane, as the paths typed into it. The
// save and the check of its answer belong to lib/files (sessionFileTransfer);
// this module only decides how those paths become terminal input. It is apart
// from the pane so that vitest can check it without one.

import { getPanelData } from "dockview-react";
import {
	type DroppedFileLike,
	type DroppedFilePayload,
	isExternalFileDrag,
	isWindowsFilePath,
	prepareDroppedFilePayloads,
} from "@/lib/files/externalFileDrop";
import { shellQuote } from "@/lib/platform/shell";

/**
 * Puts the dropped files where the session's shell can open them and answers
 * their absolute paths, one per file, already checked (`preparedFilePaths`):
 * saved on this computer, or uploaded to the Host. The caller knows the
 * session and picks which; this module only turns the answer into input.
 */
type PrepareFiles = (files: DroppedFilePayload[]) => Promise<string[]>;

export interface TerminalFileDropOptions {
	readonly prepareFiles: PrepareFiles;
	readonly activateInputTarget: () => void;
	readonly forwardUserInput: (data: string) => void | Promise<void>;
	readonly onError: (error: unknown) => void;
}

interface TerminalFileDragEvent {
	readonly dataTransfer: DataTransfer | null;
	preventDefault(): void;
	stopImmediatePropagation(): void;
}

/** A saved file's path as one word of the shell that reads it, which the
 * path's form tells. A Windows path is read by cmd.exe or PowerShell on this
 * computer and gets double quotes, which both read as one word. Inside them
 * cmd.exe still expands `%…%`, and PowerShell `$` and a backtick, and no
 * quoting keeps those literal in both; a dropped file's own name holds none
 * of them. A POSIX path, here or on a server, gets single quotes. */
export function quoteTerminalFilePath(path: string): string {
	return isWindowsFilePath(path) ? `"${path}"` : shellQuote(path);
}

export async function prepareTerminalFileDrop(
	filesLike: ArrayLike<DroppedFileLike>,
	options: Pick<TerminalFileDropOptions, "prepareFiles">,
): Promise<string> {
	const paths = await options.prepareFiles(
		await prepareDroppedFilePayloads(filesLike),
	);
	return `${paths.map(quoteTerminalFilePath).join(" ")} `;
}

export function createTerminalFileDropHandlers(
	options: TerminalFileDropOptions,
) {
	return {
		onDragOver(
			event: Pick<TerminalFileDragEvent, "dataTransfer" | "preventDefault">,
		) {
			// Dockview owns local pane drags; avoid a synchronous native type lookup
			// on every hover. Actual drops still validate their file payload below.
			if (getPanelData()) return;
			if (isExternalFileDrag(event.dataTransfer)) event.preventDefault();
		},

		async onDrop(event: TerminalFileDragEvent): Promise<boolean> {
			if (
				!isExternalFileDrag(event.dataTransfer) ||
				!event.dataTransfer?.files.length
			) {
				return false;
			}

			event.preventDefault();
			event.stopImmediatePropagation();
			try {
				options.activateInputTarget();
				const input = await prepareTerminalFileDrop(
					event.dataTransfer.files,
					options,
				);
				await options.forwardUserInput(input);
			} catch (error) {
				options.onError(error);
			}
			return true;
		},
	};
}

/**
 * capture 단계에 건다 — 앱 내부 pane 드래그에는 Files flavor가 없으므로
 * dockview의 드롭 처리와 서로 간섭하지 않는다.
 */
export function installTerminalFileDrop(
	host: HTMLElement,
	options: TerminalFileDropOptions,
): () => void {
	const handlers = createTerminalFileDropHandlers(options);
	const onDragOver = (event: DragEvent) => handlers.onDragOver(event);
	const onDrop = (event: DragEvent) => {
		void handlers.onDrop(event);
	};
	host.addEventListener("dragover", onDragOver, true);
	host.addEventListener("drop", onDrop, true);
	return () => {
		host.removeEventListener("dragover", onDragOver, true);
		host.removeEventListener("drop", onDrop, true);
	};
}
