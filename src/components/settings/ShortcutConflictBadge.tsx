import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** Says a key also runs another of the app's shortcuts. */
export function ShortcutConflictBadge({ className }: { className?: string }) {
	return (
		<span className={cn("rounded bg-status-warn/15 px-1 text-[9px] text-status-warn", className)}>
			{t("common.conflict")}
		</span>
	);
}
