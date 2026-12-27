import { useMemo, useRef } from "react";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import { sendHmuxPaneCommandInput } from "@/lib/sessions/managed/managedAgentInput";
import { terminalPaneInputAction } from "@/lib/terminal/interaction/terminalPaneInputAction";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";

/** What a terminal pane answers while no terminal is mounted in it. Its status
 * card, its Agent's large window, a background tab, a hidden window and a
 * frozen Space all take the terminal away and leave the pane, its session and
 * the actions its header and panel offer. The panel that owns the pane stands
 * for it here; a mounted terminal's own status and actions speak instead. Text
 * for the session goes through its Host, which needs no terminal here. A pane
 * that can show no terminal at all passes no binding and doesn't answer. */
export function useDetachedTerminalPane(
	paneId: string,
	context: string,
	binding: HmuxPaneBindingV1 | undefined,
): void {
	const latest = useRef(binding);
	latest.current = binding;
	const isHmux = binding !== undefined;
	const takesInput = isHmux && binding.runtime !== "hmux_session_v1";
	const entry = useMemo(
		() =>
			isHmux
				? {
						paneId,
						status: "detached" as const,
						context,
						actions: {
							...(takesInput && {
								"terminal.input": terminalPaneInputAction(
									({ text, appendEnter }) =>
										sendHmuxPaneCommandInput(
											() => latest.current,
											text,
											appendEnter,
										),
									{ readsPasteMode: false },
								),
							}),
						},
					}
				: undefined,
		[paneId, context, isHmux, takesInput],
	);
	usePaneActions(paneId, entry);
}
