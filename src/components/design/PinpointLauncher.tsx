import { Crosshair } from "lucide-react";
import { useEffect, useState } from "react";
import { DesignModeBrowserDialog } from "@/components/design/DesignModeBrowserDialog";
import { IconButton } from "@/components/ui/icon-button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { openDesignModeBrowser } from "@/lib/design/designModeBrowser";
import { onPinpointBrowserRequest } from "@/lib/design/pinpointBrowserActivation";
import { toggleDesignMode } from "@/lib/design/designModeRuntime";
import { t } from "@/lib/i18n";
import {
	useCatalogShortcuts,
	useShortcutKeys,
} from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { showToast } from "@/lib/toast";

/** The window owns one browser dialog even when the developer menu is absent. */
export function PinpointLauncher() {
	const [browserOpen, setBrowserOpen] = useState(false);
	const open = () => setBrowserOpen(true);
	const browserKeys = useShortcutKeys("pinpoint-browser");
	const selfKeys = useShortcutKeys("pinpoint-self");
	useCatalogShortcuts("capture", [
		{ id: "pinpoint-browser", yieldTo: ["terminal-first"], run: open },
	]);
	useEffect(() => onPinpointBrowserRequest(() => setBrowserOpen(true)), []);

	const dialog = (
		<DesignModeBrowserDialog
			open={browserOpen}
			onOpenChange={setBrowserOpen}
			onSubmit={(url) => {
				void openDesignModeBrowser(url)
					.then(() => {
						showToast(t("design.pinpoint.windowOpened"), 2600);
					})
					.catch((error) => {
						showToast(
							t("common.windowOpenFailed", { error: String(error) }),
							3200,
						);
					});
			}}
		/>
	);

	if (!import.meta.env.DEV) return dialog;
	const actions = [
		{
			label: t("design.pinpoint.commandLabel"),
			keys: selfKeys,
			run: () => void toggleDesignMode(),
		},
		{ label: t("design.pinpoint.openMyApp"), keys: browserKeys, run: open },
	];
	return (
		<>
			<DropdownMenu>
				<DropdownMenuTrigger asChild>
					<IconButton
						title={t("design.pinpoint.buttonLabel")}
						className="size-6 shrink-0 rounded-md hover:bg-glass-tint-hover [&_svg]:size-4"
					>
						<Crosshair />
					</IconButton>
				</DropdownMenuTrigger>
				<DropdownMenuContent align="end" className="w-60">
					{actions.map((action) => (
						<DropdownMenuItem key={action.label} onSelect={action.run}>
							<span className="min-w-0 flex-1 truncate text-xs">
								{action.label}
							</span>
							<span className="shrink-0 text-[10px] text-muted-foreground">
								{formatShortcutLabels(action.keys)}
							</span>
						</DropdownMenuItem>
					))}
				</DropdownMenuContent>
			</DropdownMenu>
			{dialog}
		</>
	);
}
