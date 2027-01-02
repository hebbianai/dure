import { Popover } from "radix-ui";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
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
/** What each press on it adds: a month of changes is over a thousand rows. */
const STEP = 50;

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
	const [shown, setShown] = useState(FEW);
	const list = useRef<HTMLUListElement>(null);
	// The button moves with the press: reading goes on at the first new sentence.
	useEffect(() => {
		if (shown === FEW) return;
		const first = list.current?.children[shown - STEP];
		first?.querySelector<HTMLElement>("[role=link]")?.focus({ preventScroll: true });
	}, [shown]);
	return (
		<section aria-labelledby={id}>
			<h3 id={id} className="mb-1.5 text-xs font-medium text-muted-foreground">
				{t(AREA_NAME[area])}
			</h3>
			<ul ref={list} className="flex flex-col gap-1.5">
				{entries.slice(0, shown).map((entry) => (
					// Some older titles end with their issue's number, which others share.
					<li key={`${entry.pr} ${entry.version} ${entry.text}`}>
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
			{entries.length > shown && (
				<Button
					type="button"
					size="xs"
					variant="ghost"
					className="mt-1 -ml-[9px] font-normal text-muted-foreground"
					onClick={() => setShown(shown + STEP)}
				>
					{t("platform.whatsNew.more", { count: entries.length - shown })}
				</Button>
			)}
		</section>
	);
}

/** What `version` changes since the one a person had, or has. */
export function WhatsNewEntries({
	version,
	since,
	entries,
	className,
}: {
	version: string;
	since?: string;
	entries: readonly WhatsNewEntry[];
	/** How high the list may get, where that differs. */
	className?: string;
}) {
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
				<div
					className={cn(
						"-mx-2 mt-3 flex max-h-[min(28rem,60vh)] flex-col gap-4 overflow-y-auto px-2 pt-0.5 pb-5 [mask-image:linear-gradient(to_bottom,black_calc(100%_-_20px),transparent)]",
						className,
					)}
				>
					{whatsNewByArea(entries).map((group) => (
						<WhatsNewGroup key={group.area} {...group} />
					))}
				</div>
			)}
		</div>
	);
}

/** What changed for this person since the version they had before. The line
 * after an update and Settings show the same list. Nothing in a build without one. */
export function WhatsNewList({ version }: { version: string }) {
	const whatsNew = useWhatsNew(version, true);
	return whatsNew?.listed ? <WhatsNewEntries version={version} {...whatsNew} /> : null;
}

/** The list above the line that offers it, as wide as the notice corner.
 * `children` draws that line around the button that opens the list, with a
 * `Popover.Anchor` in it. */
export function WhatsNewPopover({
	list,
	label,
	stays = false,
	open,
	onOpenChange,
	children,
}: {
	list: ReactNode;
	label: string;
	/** Whether the line, and the button in it, is still there after the list. */
	stays?: boolean;
	open: boolean;
	onOpenChange: (open: boolean) => void;
	children: (button: ReactNode) => ReactNode;
}) {
	// A line that ends with its list takes the button with it: the keyboard
	// then returns to where the person was before.
	const before = useRef<Element | null>(null);
	// From a line that stays, only the keyboard goes back to the button: after
	// a click, typing goes on where it was.
	const byKeyboard = useRef(false);
	return (
		<Popover.Root open={open} onOpenChange={onOpenChange}>
			{children(
				<Popover.Trigger asChild>
					<Button
						size="xs"
						variant="ghost"
						className="text-meta font-normal"
						onPointerDown={() => {
							byKeyboard.current = false;
						}}
						onKeyDown={() => {
							byKeyboard.current = true;
						}}
						onFocus={(event) => {
							before.current = event.relatedTarget;
						}}
					>
						{label}
					</Button>
				</Popover.Trigger>,
			)}
			<Popover.Portal>
				<Popover.Content
					aria-label={t("platform.whatsNew.title")}
					side="top"
					align="end"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					onOpenAutoFocus={(event) => {
						// WebKit leaves the focus where it was when a button is pressed.
						const active = document.activeElement;
						if (active && !active.matches('[aria-haspopup="dialog"]')) before.current = active;
						keepPointerOpenFocusOnSurface(event);
					}}
					onCloseAutoFocus={(event) => {
						if (stays && byKeyboard.current) return;
						event.preventDefault();
						// A press elsewhere has already said where to go on.
						if (document.activeElement && document.activeElement !== document.body) return;
						if (before.current instanceof HTMLElement) before.current.focus({ preventScroll: true });
					}}
					className={cn(
						MENU_GLASS_FILL_CLASS,
						"z-[110] w-[min(24rem,calc(100vw-2.5rem))] origin-(--radix-popover-content-transform-origin) rounded-lg px-4 pt-4 pb-1 shadow-menu inset-ring-1 inset-ring-glass-menu-hairline outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0",
					)}
				>
					{list}
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}
