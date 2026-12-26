import { type ReactNode, useState } from "react";
import {
	CopyFailureDetailsButton,
	FailureDetailsPanel,
	ViewFailureDetailsButton,
} from "@/components/common/FailureDetails";

/** A failure in words, with what the server or the connection said of it. */
export function FailureLine({ text, details, stacked = false }: {
	text: ReactNode;
	details: string;
	/** The buttons stand under the words, however short these are. */
	stacked?: boolean;
}) {
	const [open, setOpen] = useState(false);
	return (
		<span className="flex flex-col gap-2">
			<span className="flex flex-wrap items-center gap-x-1.5">
				<span className={stacked ? "basis-full text-xs text-foreground" : "text-xs text-status-warn"}>{text}</span>
				<span className="flex items-center">
					<CopyFailureDetailsButton details={details} />
					<ViewFailureDetailsButton open={open} onToggle={() => setOpen((shown) => !shown)} />
				</span>
			</span>
			{open && <FailureDetailsPanel details={details} />}
		</span>
	);
}
