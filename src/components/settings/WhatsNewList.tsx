import { Popover } from "radix-ui";
import { useEffect, useId, useRef, useState } from "react";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { MENU_GLASS_FILL_CLASS, MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";
import { keepPointerOpenFocusOnSurface } from "@/lib/ui/pointerOpenFocus";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";
import { type WhatsNewArea, type WhatsNewEntry, whatsNewByArea } from "@/lib/updates/whatsNew";
import { cn } from "@/lib/utils";

const PULL_REQUESTS = "https://github.com/hebbianai/dure/pull";
/** What an area shows before "{count} more": the list is for a few seconds. */
const FEW = 5;

/** An area has the name that the app gives the place itself. */
const AREA_NAME = {
	work: "work.title",
	phone: "settings.nav.phone",
	spaces: "workspace.desktopBar.desktops",
	settings: "settings.dialog.title",
	commandLine: "platform.whatsNew.area.commandLine",
	elsewhere: "platform.whatsNew.area.elsewhere",
} as const satisfies Record<WhatsNewArea, string>;

function WhatsNewGroup({ area, entries }: { area: WhatsNewArea; entries: readonly WhatsNewEntry[] }) {
	const id = useId();
	const [all, setAll] = useState(false);
	const list = useRef<HTMLUListElement>(null);
	// The button goes with the press: reading goes on at the first new sentence.
	useEffect(() => {
		if (all) list.current?.children[FEW]?.querySelector<HTMLElement>("[role=link]")?.focus({ preventScroll: true });
	}, [all]);
	return (
		<section aria-labelledby={id}>
			<h3 id={id} className="mb-1.5 text-xs font-medium text-muted-foreground">
				{t(AREA_NAME[area])}
			</h3>
			<ul ref={list} className="flex flex-col gap-1.5">
				{(all ? entries : entries.slice(0, FEW)).map((entry) => (
					<li key={entry.pr}>
						{/* The sentences are English in every language for now. */}
						<ExternalTextLink
							href={`${PULL_REQUESTS}/${entry.pr}`}
							textOnly
							className="justify-start no-underline hover:underline"
						>
							<span lang="en">{entry.text}</span>
						</ExternalTextLink>
					</li>
				))}
			</ul>
			{entries.length > FEW && !all && (
				<Button
					type="button"
					size="xs"
					variant="ghost"
					className="mt-1 -ml-[9px] font-normal text-muted-foreground"
					onClick={() => setAll(true)}
				>
					{t("platform.whatsNew.more", { count: entries.length - FEW })}
				</Button>
			)}
		</section>
	);
}

/** What changed for this person since the version they had before. The line
 * after an update and Settings show the same list. Nothing in a build without one. */
export function WhatsNewList({ version }: { version: string }) {
	const whatsNew = useWhatsNew(version, true);
	if (!whatsNew?.listed) return null;
	const { since, entries } = whatsNew;
	const empty = since
		? t("platform.whatsNew.onlyInternalSince", { version: since })
		: t("platform.whatsNew.onlyInternal", { version });
	return (
		<div className="text-sm text-foreground">
			<p className={cn("text-xs text-muted-foreground", entries.length === 0 && "pb-3")}>
				{entries.length === 0 ? empty : since ? t("platform.whatsNew.since", { version: since }) : `Dure ${version}`}
			</p>
			{entries.length > 0 && (
				// Inset, so that the scrolling edge cuts no focus ring, and faded over
				// its end, which shows that the list goes on.
				<div className="-mx-2 mt-3 flex max-h-[min(28rem,60vh)] flex-col gap-4 overflow-y-auto px-2 pt-0.5 pb-5 [mask-image:linear-gradient(to_bottom,black_calc(100%_-_20px),transparent)]">
					{whatsNewByArea(entries).map((group) => (
						<WhatsNewGroup key={group.area} {...group} />
					))}
				</div>
			)}
		</div>
	);
}

/** The list above the line that offers it, as wide as the notice corner.
 * Goes inside that line's `Popover.Root`. */
export function WhatsNewPopoverContent({ version }: { version: string }) {
	return (
		<Popover.Portal>
			<Popover.Content
				aria-label={t("platform.whatsNew.title")}
				side="top"
				align="end"
				sideOffset={MENU_SIDE_OFFSET}
				collisionPadding={8}
				onOpenAutoFocus={keepPointerOpenFocusOnSurface}
				className={cn(
					MENU_GLASS_FILL_CLASS,
					"z-[110] w-[min(24rem,calc(100vw-2.5rem))] origin-(--radix-popover-content-transform-origin) rounded-lg px-4 pt-4 pb-1 shadow-menu inset-ring-1 inset-ring-glass-menu-hairline outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0",
				)}
			>
				<WhatsNewList version={version} />
			</Popover.Content>
		</Popover.Portal>
	);
}
