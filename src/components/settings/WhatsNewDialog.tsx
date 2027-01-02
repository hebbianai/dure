import { useEffect, useId, useRef, useState } from "react";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";
import { type WhatsNewArea, type WhatsNewEntry, whatsNewByArea } from "@/lib/updates/whatsNew";

const PULL_REQUESTS = "https://github.com/hebbianai/dure/pull";
/** What an area shows before "Show all": the list is for a few seconds. */
const FEW = 3;

/** An area has the name that the app gives the place itself. */
const AREA_NAME = {
	work: "work.title",
	phone: "settings.nav.phone",
	spaces: "workspace.desktopBar.desktops",
	settings: "settings.dialog.title",
	commandLine: "platform.whatsNew.area.commandLine",
	elsewhere: "platform.whatsNew.area.elsewhere",
} as const satisfies Record<WhatsNewArea, string>;

function WhatsNewList({ entries }: { entries: readonly WhatsNewEntry[] }) {
	const id = useId();
	const [all, setAll] = useState(false);
	const list = useRef<HTMLDivElement>(null);
	const groups = whatsNewByArea(entries);
	const more = groups.some((group) => group.entries.length > FEW);
	// The button goes with the press: reading goes on at the first new sentence.
	useEffect(() => {
		if (all) list.current?.querySelector<HTMLElement>("[data-first-more] [role=link]")?.focus({ preventScroll: true });
	}, [all]);
	return (
		<>
			{/* Inset, so that the scrolling edge cuts no focus ring, and faded over
			    its end, which shows that the list goes on. */}
			<div
				ref={list}
				className="-mx-2 -mb-3 flex max-h-[min(28rem,60vh)] flex-col gap-4 overflow-y-auto px-2 pt-0.5 pb-5 [mask-image:linear-gradient(to_bottom,black_calc(100%_-_20px),transparent)]"
			>
				{groups.map((group, at) => {
					const first = groups.findIndex((other) => other.entries.length > FEW) === at;
					return (
						<section key={group.area} aria-labelledby={`${id}-${group.area}`}>
							<h3 id={`${id}-${group.area}`} className="mb-1.5 text-xs font-medium text-muted-foreground">
								{t(AREA_NAME[group.area])}
							</h3>
							<ul className="flex flex-col gap-1.5">
								{(all ? group.entries : group.entries.slice(0, FEW)).map((entry, index) => (
									<li key={entry.pr} data-first-more={(first && index === FEW) || undefined}>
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
						</section>
					);
				})}
			</div>
			{more && !all && (
				<Button type="button" size="sm" variant="outline" className="justify-self-start" onClick={() => setAll(true)}>
					{t("platform.whatsNew.showAll", { count: entries.length })}
				</Button>
			)}
		</>
	);
}

/** What changed for this person since the version they had before. */
export function WhatsNewDialog({
	version,
	open,
	onOpenChange,
}: {
	version: string | null | undefined;
	open: boolean;
	onOpenChange: (open: boolean) => void;
}) {
	const whatsNew = useWhatsNew(version, open);
	if (!version || !whatsNew) return null;
	const { since, entries } = whatsNew;
	const empty = since
		? t("platform.whatsNew.onlyInternalSince", { version: since })
		: t("platform.whatsNew.onlyInternal", { version });
	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent className="sm:max-w-lg">
				<DialogHeader>
					<DialogTitle>{t("platform.whatsNew.title")}</DialogTitle>
					<DialogDescription>
						{entries.length === 0 ? empty : since ? t("platform.whatsNew.since", { version: since }) : `Dure ${version}`}
					</DialogDescription>
				</DialogHeader>
				{entries.length > 0 && <WhatsNewList entries={entries} />}
			</DialogContent>
		</Dialog>
	);
}
