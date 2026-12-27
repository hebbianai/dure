import type { ReactNode } from "react";
import { ResizablePanel } from "@/components/ui/resizable-panel";
import { t } from "@/lib/i18n";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { OPEN_MIN_WIDTH_PX } from "@/lib/work/openConversations";
import { useWorkSideStore } from "@/lib/work/workSideStore";

const MIN_WIDTH = 304;

export function WorkSideFrame({ rowKey, onClose, children }: {
	rowKey?: string;
	onClose(): void;
	children: ReactNode;
}) {
	const preferred = useWorkSideStore((state) => rowKey ? state.widthByRow.get(rowKey) : undefined);
	const label = t("work.side.label");
	return (
		<ResizablePanel
			as="aside"
			side="right"
			label={label}
			preferred={preferred}
			layout={(room) => ({
				min: MIN_WIDTH,
				max: Math.max(MIN_WIDTH, room - OPEN_MIN_WIDTH_PX),
				initial: Math.min(448, room * 0.45),
			})}
			onWidth={rowKey ? (width) => useWorkSideStore.getState().setWidth(rowKey, width) : undefined}
			data-slot="work-side"
			aria-label={label}
			tabIndex={-1}
			onKeyDown={(event) => {
				if (!isUnclaimedEscape(event.nativeEvent)) return;
				event.preventDefault();
				onClose();
			}}
			style={{ minWidth: MIN_WIDTH, maxWidth: `calc(100% - ${OPEN_MIN_WIDTH_PX}px)` }}
			className="flex flex-col border-l border-glass-hairline outline-none"
		>
			{children}
		</ResizablePanel>
	);
}
