import { useMemo, useRef } from "react";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import { useWorkspaceRuntimeActive } from "@/components/workspace/WorkspaceRuntimeContext";
import {
	agentInputNotWritten,
	sendHmuxPaneCommandInput,
} from "@/lib/sessions/managed/managedAgentInput";
import { terminalPaneInputAction } from "@/lib/terminal/interaction/terminalPaneInputAction";
import { structuredTerminalAttachmentKey } from "@/lib/terminal/structuredTerminalRecordAdapter";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";

/** What a terminal pane answers while no terminal is mounted in it. Its status
 * card, its Agent's large window, a background tab, a hidden window and a
 * frozen Space all take the terminal away and leave the pane, its session and
 * the actions its header and panel offer. The panel that owns the pane stands
 * for it here; a mounted terminal's own status speaks instead. A pane that can
 * show no terminal at all passes no binding and doesn't answer.
 *
 * Text for the session goes through its Host, which needs no terminal here. A
 * Space that isn't on screen may still have its terminals mounted, but they
 * take no input there, so the pane takes it then too. */
export function useDetachedTerminalPane(
	paneId: string,
	context: string,
	binding: HmuxPaneBindingV1 | undefined,
	inputDisabled = false,
): void {
	const onScreen = useWorkspaceRuntimeActive();
	const latest = useRef(binding);
	latest.current = binding;
	const isHmux = binding !== undefined;
	const session = binding && structuredTerminalAttachmentKey(binding);
	const takesInput =
		isHmux && binding.runtime !== "hmux_session_v1" && !inputDisabled;
	const input = useMemo(
		() =>
			session !== undefined && takesInput
				? {
						"terminal.input": terminalPaneInputAction(
							({ text, appendEnter }) =>
								sendHmuxPaneCommandInput(
									session,
									() => latest.current,
									text,
									appendEnter,
									{ automated: true },
								),
							{ readsPasteMode: false, notWritten: agentInputNotWritten },
						),
					}
				: undefined,
		[session, takesInput],
	);
	const status = useMemo(
		() =>
			isHmux
				? {
						paneId,
						status: "detached" as const,
						context,
						actions: onScreen ? (input ?? {}) : {},
					}
				: undefined,
		[paneId, context, isHmux, onScreen, input],
	);
	const hidden = useMemo(
		() => (!onScreen && input ? { paneId, actions: input } : undefined),
		[paneId, onScreen, input],
	);
	// A request made for one session is refused once the pane has another.
	const owner = `${paneId}\n${session ?? ""}`;
	usePaneActions(owner, status);
	usePaneActions(owner, hidden);
}
