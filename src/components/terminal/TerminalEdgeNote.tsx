import { X } from "lucide-react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";

/** One muted line about how the terminal above it is shown. The close button
 * follows the sentence: in a large pane the far edge is thousands of pixels
 * away. */
export function TerminalEdgeNote({
	text,
	onClose,
}: {
	text: string;
	onClose(): void;
}) {
	return (
		<div className="flex items-center gap-3">
			<p
				role="status"
				className="min-w-0 text-xs leading-4 text-muted-foreground"
			>
				{text}
			</p>
			<IconButton title={t("common.close")} onClick={onClose}>
				<X />
			</IconButton>
		</div>
	);
}
