import type { ReactNode } from "react";
import { placeCornerNotice } from "@/lib/ui/composerClearance";
import { cn } from "@/lib/utils";

/** The app's notice corner: bottom-right of the window, above a composer that
 * reaches it. What shows there, and which notice goes first, is the Toaster's
 * to decide. */
export function CornerNotice({
	className,
	live,
	children,
}: {
	className?: string;
	live?: "polite";
	children: ReactNode;
}) {
	return (
		<div
			ref={placeCornerNotice}
			aria-live={live}
			className={cn("fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]", className)}
		>
			{children}
		</div>
	);
}
