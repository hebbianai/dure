import { Check } from "lucide-react";
import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** One thing in a list to choose from, chosen or not: its mark, its name,
 * perhaps a quieter word about it, and a check while chosen. One that can't
 * be chosen any more stays as it is while it is chosen. */
export function TeamChoiceRow({
	chosen,
	disabled = false,
	icon,
	label,
	detail,
	onToggle,
}: {
	chosen: boolean;
	disabled?: boolean;
	icon: ReactNode;
	label: ReactNode;
	detail?: string;
	onToggle(): void;
}) {
	return (
		<button
			type="button"
			role="checkbox"
			aria-checked={chosen}
			disabled={disabled && !chosen}
			className={cn(
				"flex h-7 w-full min-w-0 items-center gap-2 rounded-md px-2 text-left text-xs outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-50 disabled:hover:bg-transparent",
				chosen ? "text-sidebar-foreground" : "text-muted-foreground",
			)}
			onClick={onToggle}
		>
			{icon}
			<span className="min-w-0 truncate">{label}</span>
			{detail && <span className="min-w-0 shrink truncate text-meta text-muted-foreground">{detail}</span>}
			<Check aria-hidden="true" className={cn("ml-auto size-3.5 shrink-0", !chosen && "invisible")} />
		</button>
	);
}
