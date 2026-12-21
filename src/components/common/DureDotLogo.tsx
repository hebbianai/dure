import { useContext, useEffect, useRef } from "react";
import { EndlessMotion } from "@/components/ui/endless-motion";
import { cn } from "@/lib/utils";
import { installLogoDotCanvas } from "@/lib/workspace/boot/logoDotCanvas";

/** The boot logo's existing motion, once per appearance, then still. */
export function DureDotLogo({ className }: { className?: string }) {
	const canvas = useRef<HTMLCanvasElement>(null);
	const field = useRef<ReturnType<typeof installLogoDotCanvas> | null>(null);
	const rests = useContext(EndlessMotion) === null;
	useEffect(() => {
		if (!canvas.current) return;
		const installed = installLogoDotCanvas(canvas.current, {
			paused: true,
			compact: true,
			playOnce: true,
		});
		field.current = installed;
		return () => {
			installed.dispose();
			field.current = null;
		};
	}, []);
	useEffect(() => {
		field.current?.setPaused(rests);
	}, [rests]);
	return (
		<canvas
			ref={canvas}
			aria-hidden="true"
			tabIndex={-1}
			data-slot="dure-dot-logo"
			className={cn(
				"pointer-events-none aspect-square shrink-0 text-foreground",
				className,
			)}
		/>
	);
}
