import { Copy, ExternalLink } from "lucide-react";
import { type ReactElement, useRef, useState } from "react";
import { rightClickSelection } from "@/components/common/rightClickSelection";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuLabel,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { isAddressItself, linkAddress } from "@/lib/ui/linkAddress";

/** The menu of a link that leaves the app, on a right-click, the Menu key or
 * Shift+F10. It says where the link goes when the link's words don't.
 * `children` is the link, one element. A menu around it, such as its
 * message's, stays closed: this one takes the event first. */
export function LinkMenu({
	url,
	onOpen,
	children,
}: {
	url: string;
	/** What a click on the link does. */
	onOpen: () => void;
	children: ReactElement;
}) {
	const link = useRef<HTMLSpanElement>(null);
	const [words, setWords] = useState(url);
	return (
		<ContextMenu onOpenChange={(open) => open && setWords(link.current?.textContent?.trim() ?? "")}>
			<ContextMenuTrigger asChild ref={link} onKeyDown={openContextMenuFromKey} {...rightClickSelection}>
				{children}
			</ContextMenuTrigger>
			<ContextMenuContent>
				{!isAddressItself(words, url) && (
					// One line; a host too long for it goes on to the next, never cut.
					<ContextMenuLabel className="max-w-[min(26rem,var(--radix-context-menu-content-available-width))] font-normal wrap-anywhere">
						{linkAddress(url)}
					</ContextMenuLabel>
				)}
				<ContextMenuItem onSelect={onOpen}>
					<ExternalLink aria-hidden="true" />
					{t("common.openLink")}
				</ContextMenuItem>
				<ContextMenuItem onSelect={() => void copyTextToClipboard(url)}>
					<Copy aria-hidden="true" />
					{t("common.copyLink")}
				</ContextMenuItem>
			</ContextMenuContent>
		</ContextMenu>
	);
}
