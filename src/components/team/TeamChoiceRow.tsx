import { Check } from "lucide-react";
import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** One thing in a list to choose from, chosen or not: its mark, its name,
 * perhaps a quieter word about it, and a box, checked while chosen. Its name
 * reads the same either way: one not chosen is still there to choose. One
 * that can't be chosen any more stays as it is while it is chosen. */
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
			// The ring is drawn inside: a list that scrolls would cut it off.
			className="flex h-7 w-full min-w-0 shrink-0 items-center gap-2 rounded-md px-2 text-left text-xs text-foreground outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset disabled:opacity-50 disabled:hover:bg-transparent"
			onClick={onToggle}
		>
			{icon}
			<span className="min-w-0 truncate">{label}</span>
			{detail && <span className="min-w-0 shrink truncate text-meta text-muted-foreground">{detail}</span>}
			<span
				aria-hidden="true"
				className={cn(
					"ml-auto flex size-3.5 shrink-0 items-center justify-center rounded-[4px] border shadow-xs",
					chosen ? "border-primary bg-primary text-primary-foreground" : "border-input bg-input/30",
				)}
			>
				{chosen && <Check className="size-3" strokeWidth={2.5} />}
			</span>
		</button>
	);
}
