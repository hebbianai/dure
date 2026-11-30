import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Muted in-dialog notice for caller-owned progress or caveat copy. */
export function DialogNotice({
	className,
	children,
}: {
	className?: string;
	children?: ReactNode;
}) {
	return (
		<p
			className={cn(
				"rounded border border-border/60 bg-muted/30 px-2.5 py-2 text-[11px] leading-relaxed text-muted-foreground",
				className,
			)}
		>
			{children}
		</p>
	);
}
