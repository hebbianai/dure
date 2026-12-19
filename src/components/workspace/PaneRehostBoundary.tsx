import { type ReactNode, useLayoutEffect, useRef } from "react";
import { PanelStatus } from "@/components/common/PanelStatus";
import { DureLoader } from "@/components/ui/dure-loader";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { t } from "@/lib/i18n";
import {
	beginPaneContentFocus,
	currentPaneContentFocus,
	type PaneContentFocusHandle,
	retryPaneContentFocus,
} from "@/lib/workspace/pane/paneContentFocusHandoff";

/** Keep the terminal, chat or status card mounted while its explicit
 * replacement is pending, and show only that: the pane's own rehost, or a
 * `replacement` it didn't ask for, such as Update agents restarting its
 * agent, in that one's words. The pane's surfaces let what is
 * behind them through, so a cover alone would mix both texts; opacity is the
 * one way to hide what is there that no child can undo for itself. A terminal
 * takes its own surface with it, so the pane's group paints that for it
 * (`data-replaced` in index.css). Taking input away takes the focus too:
 * the pane's input takes it back once it can. */
export function PaneRehostBoundary({
	pane,
	contentSpeaks = false,
	replacement,
	children,
}: {
	pane: PaneContentFocusHandle & { readonly id: string };
	/** What a replacement this pane didn't ask for is doing, while it runs. */
	replacement?: string;
	/** The content says it is being replaced, as a status card does, and stays
	 * in view; it only takes no input meanwhile. */
	contentSpeaks?: boolean;
	children: ReactNode;
}) {
	const rehosting = usePaneActionPending(pane.id, "rehost");
	const pending = rehosting || replacement !== undefined;
	const covered = pending && !contentSpeaks;
	const content = useInertKeepingFocus(pending, pane);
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
				<div className="absolute inset-0 z-30 flex overflow-y-auto">
					<PanelStatus
						role="status"
						size="xs"
						className="m-auto h-auto w-full max-w-xs gap-3 px-6 py-5 text-center"
					>
						<DureLoader decorative size={20} />
						<div className="space-y-1">
							<p className="text-sm font-medium text-foreground">
								{rehosting || replacement === undefined
									? t("workspace.rehost.progress")
									: replacement}
							</p>
							<p className="text-xs leading-5">
								{t("workspace.rehost.progressDescription")}
							</p>
						</div>
					</PanelStatus>
				</div>
			)}
		</div>
	);
}

/** Make the content inert while `inert` holds. Focus it held goes back to
 * the pane's input, with the caret, through the pane's one focus request:
 * the input takes it once it is ready again, as a terminal is after it
 * reattaches, while the pane is still active and nothing else took the
 * focus or a press meanwhile. The attribute is set here, after the focus is
 * noted, because a browser may move the focus off an inert element as soon
 * as it sees the attribute. */
function useInertKeepingFocus(inert: boolean, pane: PaneContentFocusHandle) {
	const content = useRef<HTMLDivElement>(null);
	const covered = useRef(false);
	useLayoutEffect(() => {
		const node = content.current;
		if (!node) return;
		if (!inert) {
			if (covered.current && currentPaneContentFocus(pane)) {
				retryPaneContentFocus(pane);
			}
			covered.current = false;
			return;
		}
		covered.current = true;
		const focused = node.ownerDocument.activeElement;
		if (focused instanceof HTMLElement && node.contains(focused)) {
			const field =
				focused instanceof HTMLTextAreaElement ||
				focused instanceof HTMLInputElement
					? focused
					: null;
			const start = field?.selectionStart ?? null;
			const end = field?.selectionEnd ?? null;
			beginPaneContentFocus(
				pane,
				start !== null && end !== null ? [start, end] : undefined,
			);
		}
		node.setAttribute("inert", "");
		return () => node.removeAttribute("inert");
	}, [inert, pane]);
	return content;
}
