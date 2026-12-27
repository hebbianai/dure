import { type ReactNode, useLayoutEffect, useRef } from "react";
import { PanelStatus } from "@/components/common/PanelStatus";
import { DureLoader } from "@/components/ui/dure-loader";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { t } from "@/lib/i18n";
import {
	installTerminalRecoveryFocusTracking,
	terminalRecoveryFocusTracker,
} from "@/lib/terminal/terminalRecoveryFocus";
import {
	beginPaneContentFocus,
	currentPaneContentFocus,
	type PaneContentFocusHandle,
	retryPaneContentFocus,
} from "@/lib/workspace/pane/paneContentFocusHandoff";

/** Keep the terminal, chat or status card mounted while its explicit
 * replacement is pending, and show only that: the pane's own rehost, or a
 * `replacement` such as Update agents restarting its agent, in that one's
 * words, which also name the pane's own move to a newer Dure. The pane's surfaces let what is
 * behind them through, so a cover alone would mix both texts; opacity is the
 * one way to hide what is there that no child can undo for itself. A terminal
 * takes its own surface with it, so the pane's group paints that for it
 * (`data-replaced` in index.css). Taking input away takes the focus too:
 * the pane's input takes it back once it can. */
export function PaneRehostBoundary({
	pane,
	contentSpeaks = false,
	replacement,
	replacementAction,
	children,
}: {
	pane: PaneContentFocusHandle & { readonly id: string };
	/** What moving the pane's agent to a newer Dure is doing, while it runs:
	 * Update agents' restart, or the pane's own request. */
	replacement?: string;
	replacementAction?: ReactNode;
	/** The content says it is being replaced, as a status card does, and stays
	 * in view. It takes input only when it offers its own action. */
	contentSpeaks?: boolean;
	children: ReactNode;
}) {
	const rehosting = usePaneActionPending(pane.id, "rehost");
	const pending = rehosting || replacement !== undefined;
	const covered = pending && !contentSpeaks;
	const content = useCoverFocus(pending && !(contentSpeaks && replacementAction), pane);
	const retainFocus = () =>
		beginPaneContentFocus(pane, currentPaneContentFocus(pane)?.selection);
	return (
		<div className="relative h-full min-h-0 min-w-0">
			<div
				ref={content}
				data-replaced={covered || undefined}
				className="h-full min-h-0 data-replaced:opacity-0"
				aria-hidden={covered || undefined}
			>
				{children}
			</div>
			{covered && (
				// A press on the cover is for this pane: its input takes the focus
				// once it can, and the browser doesn't move it onto the dock meanwhile.
				<div
					className="absolute inset-0 z-30 flex overflow-y-auto"
					onFocus={retainFocus}
					onPointerDown={retainFocus}
					onMouseDown={(event) => event.preventDefault()}
				>
					<PanelStatus
						role="status"
						size="xs"
						className="m-auto h-auto w-full max-w-xs gap-3 px-6 py-5 text-center"
					>
						{!replacementAction && <DureLoader decorative size={20} />}
						<div className="space-y-1">
							<p className="text-sm font-medium text-foreground">
								{replacement ?? t("workspace.rehost.progress")}
							</p>
							{!replacementAction && (
								<p className="text-xs leading-5">
									{t("workspace.rehost.progressDescription")}
								</p>
							)}
						</div>
						{replacementAction}
					</PanelStatus>
				</div>
			)}
		</div>
	);
}

type Caret = readonly [start: number, end: number];

/** Make the content inert while `inert` holds. Focus it held goes back to
 * the pane's input, with the caret, through the pane's one focus request:
 * the input takes it once it is ready again, as a terminal is after it
 * reattaches, while the pane is still active and nothing else took the
 * focus or a press. Focus the content lost to nothing just before, as when
 * its input was disabled a commit before the cover came, counts the same
 * if nothing was pressed or focused since. The attribute is set here, after
 * the focus is read, because a browser may move the focus off an inert
 * element as soon as it sees the attribute. */
function useCoverFocus(inert: boolean, pane: PaneContentFocusHandle) {
	const content = useRef<HTMLDivElement>(null);
	const covered = useRef(false);
	const lost = useRef<{ caret?: Caret; revision: number } | null>(null);
	useLayoutEffect(() => {
		const node = content.current;
		if (!node) return;
		installTerminalRecoveryFocusTracking(node.ownerDocument);
		const left = (event: FocusEvent) => {
			lost.current =
				event.relatedTarget === null
					? {
							caret: caretOf(event.target),
							revision: terminalRecoveryFocusTracker.snapshot(),
						}
					: null;
		};
		const entered = () => {
			lost.current = null;
		};
		node.addEventListener("focusout", left);
		node.addEventListener("focusin", entered);
		return () => {
			node.removeEventListener("focusout", left);
			node.removeEventListener("focusin", entered);
		};
	}, []);
	useLayoutEffect(() => {
		const node = content.current;
		if (!node) return;
		if (!inert) {
			if (covered.current) handFocusBack(pane);
			covered.current = false;
			return;
		}
		covered.current = true;
		const document = node.ownerDocument;
		const focused = document.activeElement;
		const before = lost.current;
		lost.current = null;
		if (focused instanceof Element && node.contains(focused)) {
			beginPaneContentFocus(pane, caretOf(focused));
		} else if (
			(focused === null || focused === document.body) &&
			before !== null &&
			terminalRecoveryFocusTracker.unchanged(before.revision)
		) {
			beginPaneContentFocus(pane, before.caret);
		}
		node.setAttribute("inert", "");
		return () => node.removeAttribute("inert");
	}, [inert, pane]);
	return content;
}

/** The cover went: the pane's input takes a request still standing now if
 * it can, as one asked for now, since the cover's seconds are not the
 * input's latency. */
function handFocusBack(pane: PaneContentFocusHandle) {
	const standing = currentPaneContentFocus(pane);
	if (
		!standing ||
		!terminalRecoveryFocusTracker.unchanged(standing.focusRevision)
	) {
		return;
	}
	beginPaneContentFocus(pane, standing.selection);
	retryPaneContentFocus(pane);
}

function caretOf(target: EventTarget | null): Caret | undefined {
	const field =
		target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement
			? target
			: null;
	const start = field?.selectionStart ?? null;
	const end = field?.selectionEnd ?? null;
	return start !== null && end !== null ? [start, end] : undefined;
}
