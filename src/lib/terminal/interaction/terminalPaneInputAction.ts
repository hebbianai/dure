import { definePaneAction } from "@/lib/workspace/pane/paneAction";
import type { PaneQuickCommandTarget } from "@/lib/workspace/pane/paneQuickCommandTarget";

/** Whoever sends owns input fencing and receipts: the mounted terminal's
 * controller, or the session's Host where the pane shows no terminal.
 * `readsPasteMode` says whether the sender knows if the program takes a paste
 * as one piece. Lines pasted into one that doesn't would each run. */
export function terminalPaneInputAction(
	send: PaneQuickCommandTarget,
	{
		readsPasteMode = true,
		notWritten = () => false,
	}: {
		readonly readsPasteMode?: boolean;
		/** Whether a failure certainly wrote nothing. */
		readonly notWritten?: (error: unknown) => boolean;
	} = {},
) {
	return definePaneAction(
		{
			description:
				"Paste text into this terminal; optionally press Enter after the paste is written to the PTY. Applied confirms input delivery, not command completion.",
			parameters: {
				text: { type: "string", required: true },
				appendEnter: { type: "boolean", description: "Defaults to false." },
			},
		},
		async ({ text, appendEnter }) => {
			const input = text as string;
			if (
				Array.from(input).some((character) => {
					const code = character.charCodeAt(0);
					return (
						(code < 32 && code !== 9 && code !== 10 && code !== 13) ||
						code === 127
					);
				})
			) {
				return {
					outcome: "refused",
					error: {
						code: "terminal_input_invalid",
						message: "Text must not contain terminal control characters.",
						retryable: false,
					},
				};
			}
			if (!readsPasteMode && /[\r\n]/.test(input)) {
				return {
					outcome: "refused",
					error: {
						code: "terminal_input_invalid",
						message:
							"This pane shows no terminal now, so it takes one line at a time. Nothing was sent.",
						retryable: false,
						nextAction:
							"send each line by itself, or show the pane and send the text again",
					},
				};
			}
			try {
				await send({
					id: "terminal.input",
					label: "Terminal input",
					text: input,
					appendEnter: appendEnter === true,
				});
				return { outcome: "applied" };
			} catch (error) {
				if (notWritten(error)) {
					return {
						outcome: "refused",
						error: {
							code: "pane_action_unavailable",
							message: `The session took no input, and nothing was written: ${error instanceof Error ? error.message : String(error)}`,
							retryable: false,
						},
					};
				}
				return {
					outcome: "failed",
					error: {
						code: "terminal_input_unconfirmed",
						message:
							"Terminal input was not fully confirmed. Inspect the terminal before sending new input.",
						retryable: false,
					},
				};
			}
		},
	);
}
