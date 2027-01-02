import { Download, RotateCw } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { RAIL_ICON_SIZE, RAIL_ITEM_BASE, railItemSurface } from "@/lib/sidebar/railTone";
import { appReleaseMessageKey, closeUpdateCard, openUpdateCard } from "@/lib/updates/updateNotice";
import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { cn } from "@/lib/utils";

/** The word under the icon, only where the button holds all of it: a longer
 * language keeps the filled button alone. Measured again when the font or the
 * language changes its width. */
function WholeWord({ word }: { word: string }) {
	const ref = useRef<HTMLSpanElement>(null);
	const [fits, setFits] = useState(true);
	useLayoutEffect(() => {
		const element = ref.current;
		const room = element?.parentElement;
		if (!element || !room) return;
		const measure = () => setFits(element.offsetWidth <= room.clientWidth);
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, []);
	return (
		<span ref={ref} className={cn("w-max px-0.5 text-2xs leading-3 font-medium", !fits && "invisible absolute")}>
			{word}
		</span>
	);
}

/** What waits to be updated, above Settings; a press opens its card.
 *
 * A newer Dure is a filled button that says what to do (#5740): a grey mark
 * went unseen. It speaks by brightness, never the attention colour, since
 * orange on this rail means that an agent waits for the person. Updates of the
 * provider tools alone are optional maintenance and stay a quiet, counted mark
 * (owner call 2026-09-15). */
export function RailUpdateButton() {
	const { notices, open, unresolvedCount: count } = useUpdateNoticeSnapshot();
	if (count === 0) return null;
	const release = notices.find((notice) => notice.appRelease)?.appRelease;
	const label = release
		? t(appReleaseMessageKey(release), { version: release.version })
		: count === 1
			? t("sidebar.rail.updatesNeedAction.one")
			: t("sidebar.rail.updatesNeedAction", { count });
	// Alone, without its word, the button tells the two apart by its icon.
	const Icon = release?.restarts ? RotateCw : Download;
	const word = release && t(release.restarts ? "sidebar.rail.restart" : "common.update");
	return (
		<Titled title={label} side="right">
			<button
				type="button"
				className={cn(
					RAIL_ITEM_BASE,
					word
						? "h-auto min-h-9 w-11.5 flex-col gap-0.5 bg-primary py-1.5 text-primary-foreground hover:bg-primary/80 focus-visible:outline-2 focus-visible:outline-offset-1"
						: railItemSurface(false),
					"relative",
				)}
				aria-label={word ? `${word} · ${label}` : label}
				aria-expanded={open}
				// Closing the card leaves the button in place.
				onClick={open ? closeUpdateCard : openUpdateCard}
			>
				<Icon className={RAIL_ICON_SIZE} />
				{word ? (
					<WholeWord word={word} />
				) : (
					<span
						// A neutral count in the selection tint: brightness says "worth a
						// look", the app's rule.
						className="absolute -top-0.5 -right-0.5 min-w-3.5 rounded-full bg-foreground/[0.13] px-1 text-center text-[9px] leading-3.5 font-semibold text-foreground"
						aria-hidden="true"
					>
						{Math.min(count, 99)}
					</span>
				)}
			</button>
		</Titled>
	);
}
