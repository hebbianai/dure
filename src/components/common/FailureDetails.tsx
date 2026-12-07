/**
 * The detail affordance of a failure: copy its technical details, and show
 * them on demand.
 *
 * The sentence beside it says what happened in words. The codes, file names
 * and raw messages a person may pass on stay here, out of the sentence. The
 * terminal error cover and Settings → Mobile share it.
 */

import { Check, Copy, Info } from "lucide-react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";

export function CopyFailureDetailsButton({ details }: { details: string }) {
	const { status, copy } = useCopyFeedback({ resetMs: 1500 });
	return (
		<IconButton
			title={t("common.copyErrorDetails")}
			onClick={() => void copy(details)}
		>
			{status === "copied" ? <Check /> : <Copy />}
		</IconButton>
	);
}

export function ViewFailureDetailsButton({
	open,
	onToggle,
}: {
	open: boolean;
	onToggle: () => void;
}) {
	return (
		<IconButton
			title={t("common.viewErrorDetails")}
			pressed={open}
			onClick={onToggle}
		>
			<Info />
		</IconButton>
	);
}

export function FailureDetailsPanel({ details }: { details: string }) {
	return (
		<pre className="max-h-48 w-full min-w-0 overflow-y-auto rounded-md border border-border/50 bg-muted/30 p-2.5 text-left text-[11px] leading-4 break-words whitespace-pre-wrap text-muted-foreground select-text">
			{details}
		</pre>
	);
}
