import { Copy, ExternalLink } from "lucide-react";
import type { ReactElement } from "react";
import { useRightClickSelection } from "@/components/common/useRightClickSelection";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";

/** The menu of a link that leaves the app, on a right-click, the Menu key or
 * Shift+F10. `children` is the link, one element. A menu around it, such as
 * its message's, stays closed: this one takes the event first. */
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
	const selection = useRightClickSelection();
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild onKeyDown={openContextMenuFromKey} {...selection}>
				{children}
			</ContextMenuTrigger>
			<ContextMenuContent>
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
