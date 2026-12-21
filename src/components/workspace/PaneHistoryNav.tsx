import { ArrowLeft, ArrowRight } from "lucide-react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import {
	navigateWindowHistory,
	useWindowHistory,
} from "@/lib/workspace/window/windowPlaceNavigation";

/** Arrows, configured shortcuts and mouse navigation share this window's cursor. */
export function PaneHistoryNav() {
	const { back, forward } = useWindowHistory();
	return (
		<div
			className="flex shrink-0 items-center gap-0.5"
			data-nodrag
			data-window-history
		>
			<IconButton
				title={t("workspace.titleBar.historyBack")}
				className="size-6 shrink-0 rounded-md hover:bg-glass-tint-hover [&_svg]:size-4"
				disabled={!back}
				onClick={() => navigateWindowHistory("back")}
			>
				<ArrowLeft />
			</IconButton>
			<IconButton
				title={t("workspace.titleBar.historyForward")}
				className="size-6 shrink-0 rounded-md hover:bg-glass-tint-hover [&_svg]:size-4"
				disabled={!forward}
				onClick={() => navigateWindowHistory("forward")}
			>
				<ArrowRight />
			</IconButton>
		</div>
	);
}
