import type { ReactNode } from "react";
import {
	CopyFailureDetailsButton,
	FailureDetailsPanel,
	ViewFailureDetailsButton,
} from "@/components/common/FailureDetails";
import { PanelStatus } from "@/components/common/PanelStatus";
import { StatusCardMessage } from "@/components/common/StatusCardMessage";
import { Button } from "@/components/ui/button";
import { Titled } from "@/components/ui/tooltip";
import type { SessionRecoveryCopy } from "@/lib/terminal/sessionRecoveryCopy";
import type { PaneActionHandler } from "@/lib/workspace/pane/paneAction";

/** Where the message about a lost session sits: over a terminal, or as what a
 * status card says.
 *
 * Over a terminal it paints nothing, and the terminal's text is hidden while it
 * is there (`data-message` on its `group/terminal`). The pane's surfaces let
 * what is behind them through, so a cover that paints one mixes both texts
 * (#1623), and one that paints another, or none of it translucent, changes the
 * pane's colour the moment its session drops (owner report 2026-09-14). */
export type SessionRecoveryPlacement = "pane" | "card";

/** One way on, offered as a button and as the pane's action of that name. */
export interface SessionRecoveryAction {
	readonly name: string;
	readonly label: ReactNode;
	readonly run: PaneActionHandler;
}

/** The session is on its way back; there is nothing for a person to do. */
export function SessionRecoveryProgress({
	placement,
	text,
}: {
	placement: SessionRecoveryPlacement;
	text: string;
}) {
	if (placement === "card") return <StatusCardMessage text={text} />;
	return (
		<PanelStatus
			role="status"
			size="xs"
			className="absolute inset-0 z-10 p-4"
		>
			<p>{text}</p>
		</PanelStatus>
	);
}

/** Why the pane has no session and the ways on, the first of them the one to
 * take. */
export function SessionRecoveryMessage({
	placement,
	copy,
	failure,
	actions,
	details,
	detailsOpen,
	onDetailsOpenChange,
}: {
	placement: SessionRecoveryPlacement;
	copy: SessionRecoveryCopy;
	/** What became of the last attempt. */
	failure?: string;
	actions: readonly SessionRecoveryAction[];
	details: string;
	detailsOpen: boolean;
	onDetailsOpenChange(open: boolean): void;
}) {
	const card = placement === "card";
	const controls = (
		<>
			{actions.map(({ name, label, run }, index) => (
				<Button
					key={name}
					size={card ? "xs" : "sm"}
					variant={index === 0 ? "default" : "outline"}
					className="max-w-full"
					onClick={() => void run().catch(() => {})}
				>
					{label}
				</Button>
			))}
			<span className="flex items-center gap-1.5">
				<CopyFailureDetailsButton details={details} />
				<ViewFailureDetailsButton
					open={detailsOpen}
					onToggle={() => onDetailsOpenChange(!detailsOpen)}
				/>
			</span>
		</>
	);
	const detailsPanel = detailsOpen && <FailureDetailsPanel details={details} />;
	if (card) {
		return (
			<StatusCardMessage
				text={failure ?? copy.card}
				actions={controls}
			>
				{detailsPanel}
			</StatusCardMessage>
		);
	}
	const { title, body, path } = copy;
	// The pane has no terminal content while detached, so recovery is an
	// inline empty state. It stays centered when it fits and scrolls when short.
	return (
		<div className="absolute inset-0 z-10 flex overflow-y-auto">
			<PanelStatus
				role="status"
				size="xs"
				className="m-auto h-auto w-full max-w-md min-w-0 gap-2.5 p-4"
			>
				<p className="text-sm font-medium text-foreground">{title}</p>
				<p className="text-center text-xs leading-5 text-muted-foreground">
					{body}
				</p>
				{path && (
					<Titled title={path}>
						<code className="max-w-full truncate rounded bg-muted/40 px-1.5 py-0.5 text-[11px] text-muted-foreground">
							{path}
						</code>
					</Titled>
				)}
				<div className="mt-0.5 flex flex-wrap items-center justify-center gap-1.5">
					{controls}
				</div>
				{failure && <p className="text-xs text-muted-foreground">{failure}</p>}
				{detailsPanel}
			</PanelStatus>
		</div>
	);
}
