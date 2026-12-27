import { ArrowLeft, ArrowRight } from "lucide-react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutTooltip } from "@/lib/settings/shortcutBindings";
import {
	navigateWindowHistory,
	useWindowHistory,
} from "@/lib/workspace/window/windowPlaceNavigation";

/** Arrows, configured shortcuts and mouse navigation share this window's cursor. */
export function PaneHistoryNav() {
	const { back, forward } = useWindowHistory();
	const backKeys = useShortcutKeys("focus-pane-previous");
	const forwardKeys = useShortcutKeys("focus-pane-next");
	const backLabel = t("workspace.titleBar.historyBack");
	const forwardLabel = t("workspace.titleBar.historyForward");
	return (
		<div
			className="flex shrink-0 items-center gap-0.5"
			data-nodrag
			data-window-history
		>
			<IconButton
				title={formatShortcutTooltip(backLabel, backKeys)}
				aria-label={backLabel}
				className="size-6 shrink-0 rounded-md hover:bg-glass-tint-hover [&_svg]:size-4"
				disabled={!back}
				onClick={() => navigateWindowHistory("back")}
			>
				<ArrowLeft />
			</IconButton>
			<IconButton
				title={formatShortcutTooltip(forwardLabel, forwardKeys)}
				aria-label={forwardLabel}
				className="size-6 shrink-0 rounded-md hover:bg-glass-tint-hover [&_svg]:size-4"
				disabled={!forward}
				onClick={() => navigateWindowHistory("forward")}
			>
				<ArrowRight />
			</IconButton>
		</div>
	);
}
