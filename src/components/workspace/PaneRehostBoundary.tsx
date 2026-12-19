import { type ReactNode, useLayoutEffect, useRef } from "react";
import { PanelStatus } from "@/components/common/PanelStatus";
import { DureLoader } from "@/components/ui/dure-loader";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { t } from "@/lib/i18n";

/** Keep the terminal, chat or status card mounted while its explicit
 * replacement is pending, and show only that: the pane's own rehost, or a
 * `replacement` it didn't ask for, such as Update agents restarting its
 * agent, in that one's words. The pane's surfaces let what is
 * behind them through, so a cover alone would mix both texts; opacity is the
 * one way to hide what is there that no child can undo for itself. A terminal
 * takes its own surface with it, so the pane's group paints that for it
 * (`data-replaced` in index.css). Taking input away takes the focus too;
 * it comes back when the cover goes. */
export function PaneRehostBoundary({
	paneId,
	contentSpeaks = false,
	replacement,
	children,
}: {
	paneId: string;
	/** What a replacement this pane didn't ask for is doing, while it runs. */
	replacement?: string;
	/** The content says it is being replaced, as a status card does, and stays
	 * in view; it only takes no input meanwhile. */
	contentSpeaks?: boolean;
	children: ReactNode;
}) {
	const rehosting = usePaneActionPending(paneId, "rehost");
	const pending = rehosting || replacement !== undefined;
	const covered = pending && !contentSpeaks;
	const content = useInertKeepingFocus(pending);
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

/** Make the content inert while `inert` holds, and then give the focus back
 * where it was, with the caret, as long as the person went nowhere else
 * meanwhile: nothing took the focus and no press landed outside this pane.
 * The attribute is set here, after the focus is noted, because a browser may
 * move the focus off an inert element as soon as it sees the attribute. */
function useInertKeepingFocus(inert: boolean) {
	const content = useRef<HTMLDivElement>(null);
	const giveBack = useRef<(() => void) | null>(null);
	useLayoutEffect(() => {
		const node = content.current;
		if (!node) return;
		if (!inert) {
			giveBack.current?.();
			giveBack.current = null;
			return;
		}
		const document = node.ownerDocument;
		const focused = document.activeElement;
		const held =
			focused instanceof HTMLElement && node.contains(focused) ? focused : null;
		const field =
			held instanceof HTMLTextAreaElement || held instanceof HTMLInputElement
				? held
				: null;
		const start = field?.selectionStart ?? null;
		const end = field?.selectionEnd ?? null;
		let wentElsewhere = false;
		const pressed = (event: PointerEvent) => {
			if (!node.parentElement?.contains(event.target as Node | null)) {
				wentElsewhere = true;
			}
		};
		document.addEventListener("pointerdown", pressed, true);
		node.setAttribute("inert", "");
		giveBack.current = () => {
			const now = document.activeElement;
			if (
				wentElsewhere ||
				!held?.isConnected ||
				(now !== null && now !== document.body)
			) {
				return;
			}
			held.focus({ preventScroll: true });
			if (field && start !== null && end !== null) {
				field.setSelectionRange(start, end);
			}
		};
		return () => {
			document.removeEventListener("pointerdown", pressed, true);
			node.removeAttribute("inert");
		};
	}, [inert]);
	return content;
}
