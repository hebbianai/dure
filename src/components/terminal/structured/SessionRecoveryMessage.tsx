import type { ReactNode } from "react";
import {
	CopyFailureDetailsButton,
	FailureDetailsPanel,
	ViewFailureDetailsButton,
} from "@/components/common/FailureDetails";
import { StatusCardMessage } from "@/components/common/StatusCardMessage";
import { DockedSessionMessage } from "@/components/terminal/SessionRegion";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { SessionRecoveryCopy } from "@/lib/terminal/sessionRecoveryCopy";
import type { PaneActionHandler } from "@/lib/workspace/pane/paneAction";

/** Where a message about a pane's session sits: docked below the session, or
 * as what a status card says. */
export type SessionMessagePlacement = "pane" | "card";

/** One line about a pane's session and what a person can do about it. */
export function SessionMessage({
	placement,
	text,
	actions,
	keepActionInline = false,
	children,
}: {
	placement: SessionMessagePlacement;
	text: ReactNode;
	actions?: ReactNode;
	/** A single short button stays beside the message, which can wrap. */
	keepActionInline?: boolean;
	/** More about it, on request. */
	children?: ReactNode;
}) {
	if (placement === "card") {
		return (
			<StatusCardMessage text={text} actions={actions}>
				{children}
			</StatusCardMessage>
		);
	}
	return (
		<DockedSessionMessage>
			<div className="flex flex-col gap-1.5">
				{/* As high without actions as with them, so it does not jump. */}
				<div className="flex min-h-6 flex-wrap items-center gap-x-3 gap-y-1.5">
					<p
						role="status"
						className={cn(
							"min-w-0 flex-1 text-xs leading-4 text-muted-foreground",
							!keepActionInline && "basis-56",
						)}
					>
						{text}
					</p>
					{actions && (
						<div className="flex max-w-full flex-wrap items-center gap-1.5">
							{actions}
						</div>
					)}
				</div>
				{children}
			</div>
		</DockedSessionMessage>
	);
}

/** One way on, offered as a button and as the pane's action of that name. */
export interface SessionRecoveryAction {
	readonly name: string;
	readonly label: ReactNode;
	readonly run: PaneActionHandler;
}

/** Why the pane has no session and the ways on, the first of them the one to
 * take. */
export function SessionRecoveryMessage({
	placement,
	copy,
	instead,
	actions,
	details,
	detailsOpen,
	onDetailsOpenChange,
}: {
	placement: SessionMessagePlacement;
	copy: SessionRecoveryCopy;
	/** Where the conversation goes on, or what became of the last attempt; it
	 * stands in for the reason. */
	instead?: ReactNode;
	actions: readonly SessionRecoveryAction[];
	details: string;
	detailsOpen: boolean;
	onDetailsOpenChange(open: boolean): void;
}) {
	return (
		<SessionMessage
			placement={placement}
			text={instead ?? copy[placement]}
			actions={
				<>
					{actions.map(({ name, label, run }) => (
						<Button
							key={name}
							size="xs"
							variant="outline"
							wrap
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
			}
		>
			{detailsOpen && <FailureDetailsPanel details={details} />}
		</SessionMessage>
	);
}
