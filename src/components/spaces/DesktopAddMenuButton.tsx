import { CirclePlus, Globe, Plus, Smartphone } from "lucide-react";
import { ProviderGlyph, TerminalGlyph } from "@/components/agents/ProviderLogo";
import { memo, useEffect, useRef, useState } from "react";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverMenuButton } from "@/components/ui/hover-menu-button";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import {
	type DureBackendProfileSummary,
	hostBackend,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import type { RepositoryQuickAddTarget } from "@/lib/spaces/repositoryQuickAdd";
import { useSpaceSshHosts } from "./useSpacesPaneState";
import { PROVIDERS, type Provider } from "@/types";
import { t } from "@/lib/i18n";
import { MENU_WIDTH_FITS_ITEMS_CLASS } from "@/lib/ui/menuSurface";
import { openMobileSimulatorPanelOnDesktop } from "@/lib/workspace/dock/openMobileSimulatorPanel";
import { openBrowserPanelOnDesktop } from "@/lib/workspace/dock/openBrowserPanel";

export interface SpaceAgentStart {
	sshFolder?: { hostId: string; path: string };
	onAddAgent(
		desktopId: string,
		target: RepositoryQuickAddTarget,
		provider: Provider,
	): Promise<void>;
}

/** Mounted only while the menu is open. Only a readable profile catalog
 * can say the server has no backend. Its current health cannot. */
function ServerAgentMenu({
	folder,
	start,
	busy,
}: {
	folder: NonNullable<SpaceAgentStart["sshFolder"]>;
	start(provider: Provider): void;
	busy: boolean;
}) {
	const hosts = useSpaceSshHosts();
	const host = hosts.find(({ id }) => id === folder.hostId);
	const providers = useAvailableProviders();
	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>();
	useEffect(() => {
		let current = true;
		void listDureBackendProfilesIfAny()
			.then((catalog) => {
				if (current) setProfiles(catalog);
			})
			.catch(() => {});
		return () => {
			current = false;
		};
	}, []);
	if (
		!host ||
		!profiles ||
		profiles.some((profile) => profile.hostLinkUnread) ||
		hostBackend(host.id, profiles, hosts).kind !== "none"
	)
		return null;
	return (
		<DropdownMenuSub>
			<DropdownMenuSubTrigger disabled={busy}>
				<CirclePlus />
				<span className="text-xs">{t("common.startNewAgent")}</span>
			</DropdownMenuSubTrigger>
			<DropdownMenuSubContent className={MENU_WIDTH_FITS_ITEMS_CLASS}>
				<DropdownMenuLabel>
					{host.name} · {folder.path}
				</DropdownMenuLabel>
				{providers.map((provider) => (
					<DropdownMenuItem key={provider} onSelect={() => start(provider)}>
						<ProviderGlyph provider={provider} />
						{PROVIDERS[provider].label}
					</DropdownMenuItem>
				))}
			</DropdownMenuSubContent>
		</DropdownMenuSub>
	);
}

export const DesktopAddMenuButton = memo(function DesktopAddMenuButton({
	desktop,
	sshFolder,
	onAddAgent,
	onAddTerminal,
	triggerClassName = "opacity-0 transition-opacity group-hover/desktop:opacity-100 data-[state=open]:opacity-100",
}: SpaceAgentStart & {
	desktop: { readonly id: string; readonly name: string };
	onAddTerminal: (desktopId: string) => void;
	/** 그룹 헤더는 hover에서, Spaces 상단은 항상 트리거를 노출한다. */
	triggerClassName?: string;
}) {
	const [starting, setStarting] = useState(false);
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
			{/* Last: it appears once the profile catalog is read, and must not
			    move the items above it from under the pointer. */}
			{sshFolder && (
				<ServerAgentMenu
					folder={sshFolder}
					busy={starting}
					start={(provider) => {
						if (starting) return;
						setStarting(true);
						void onAddAgent(desktop.id, sshFolder, provider).finally(() =>
							setStarting(false),
						);
					}}
				/>
			)}
		</HoverMenuButton>
	);
});
