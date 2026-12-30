import { Globe, Plus, Smartphone } from "lucide-react";
import { TerminalGlyph } from "@/components/agents/ProviderLogo";
import { memo, useRef } from "react";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { HoverMenuButton } from "@/components/ui/hover-menu-button";
import { t } from "@/lib/i18n";
import { MENU_WIDTH_FITS_ITEMS_CLASS } from "@/lib/ui/menuSurface";
import { openMobileSimulatorPanelOnDesktop } from "@/lib/workspace/dock/openMobileSimulatorPanel";
import { openBrowserPanelOnDesktop } from "@/lib/workspace/dock/openBrowserPanel";

export const DesktopAddMenuButton = memo(function DesktopAddMenuButton({
	desktop,
	onAddTerminal,
	triggerClassName = "opacity-0 transition-opacity group-hover/desktop:opacity-100 data-[state=open]:opacity-100",
}: {
	desktop: { readonly id: string; readonly name: string };
	onAddTerminal: (desktopId: string) => void;
	/** 그룹 헤더는 hover에서, Spaces 상단은 항상 트리거를 노출한다. */
	triggerClassName?: string;
}) {
	const openingTerminal = useRef(false);
	return (
		<HoverMenuButton
			title={t("spaces.desktop.addTo", { name: desktop.name })}
			icon={<Plus />}
			triggerClassName={triggerClassName}
			contentClassName={MENU_WIDTH_FITS_ITEMS_CLASS}
			onCloseAutoFocus={(event) => {
				// Restoring the trigger would cancel the new pane's input focus.
				if (openingTerminal.current) event.preventDefault();
				openingTerminal.current = false;
			}}
		>
			<DropdownMenuItem
				onSelect={() => {
					openingTerminal.current = true;
					onAddTerminal(desktop.id);
				}}
			>
				<TerminalGlyph className="size-3.5" />
				<span className="text-xs">{t("common.openTerminal")}</span>
			</DropdownMenuItem>
			<DropdownMenuItem onSelect={() => openBrowserPanelOnDesktop(desktop.id)}>
				<Globe />
				<span className="text-xs">{t("common.openBrowser")}</span>
			</DropdownMenuItem>
			<DropdownMenuItem
				onSelect={() => openMobileSimulatorPanelOnDesktop(desktop.id)}
			>
				<Smartphone />
				<span className="text-xs">{t("panels.mobile.title")}</span>
			</DropdownMenuItem>
		</HoverMenuButton>
	);
});
