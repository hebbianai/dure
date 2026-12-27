import { ChevronLeft, ChevronRight } from "lucide-react";
import { useState } from "react";
import { UpdateNoticeCard } from "@/components/common/UpdateNoticeCard";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import {
	closeUpdateCard,
	type UpdateNoticeSnapshot,
} from "@/lib/updates/updateNotice";

/** The update card: one waiting update at a time, with arrows to the others. */
export function UpdateNoticeQueue({
	notices,
}: {
	notices: UpdateNoticeSnapshot["notices"];
}) {
	const [selection, setSelection] = useState<{
		source: string;
		head: string;
	}>();
	const head = notices[0];
	if (!head) return null;
	const headIdentity = JSON.stringify([head.sourceRef, head.revision]);
	const selectedIndex =
		head.phase !== "running" && selection?.head === headIdentity
			? notices.findIndex((notice) => notice.sourceRef === selection.source)
			: 0;
	const index = Math.max(0, selectedIndex);
	const selected = notices[index];
	const choose = (direction: number) =>
		setSelection({
			source:
				notices[(index + direction + notices.length) % notices.length]
					.sourceRef,
			head: headIdentity,
		});
	return (
		<div>
			<UpdateNoticeCard
				notice={selected}
				onDismiss={closeUpdateCard}
			/>
			{notices.length > 1 ? (
				<nav
					aria-label={t("updates.queue.label")}
					className="pointer-events-auto mt-2 flex items-center justify-end gap-2 text-xs text-muted-foreground"
				>
					<IconButton
						title={t("updates.queue.previous")}
						disabled={head.phase === "running"}
						onClick={() => choose(-1)}
					>
						<ChevronLeft />
					</IconButton>
					<span>
						{t("updates.queue.position", {
							current: index + 1,
							total: notices.length,
						})}
					</span>
					<IconButton
						title={t("updates.queue.next")}
						disabled={head.phase === "running"}
						onClick={() => choose(1)}
					>
						<ChevronRight />
					</IconButton>
				</nav>
			) : null}
		</div>
	);
}
