import { Check, CopyPlus, FileText } from "lucide-react";
import { useState } from "react";
import { AccountServerText } from "@/components/agents/AccountServerText";
import type { AccountServersOffer } from "@/components/agents/useAccountServersOffer";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import {
	DropdownMenuCheckboxItem,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { serverNames } from "@/lib/agents/accountServers";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

function TickBox({ ticked }: { ticked: boolean }) {
	return (
		<span className="flex h-4 w-3 shrink-0 items-center">
			<span
				className={cn(
					"flex size-3 items-center justify-center rounded-[3px] border",
					ticked
						? "border-foreground bg-foreground text-background"
						: "border-muted-foreground/60",
				)}
			>
				{ticked && <Check className="size-2.5" strokeWidth={3} />}
			</span>
		</span>
	);
}

/** The lines an agent's account menu has for servers that stay behind: one,
 * folded, until somebody opens it. */
export function AccountServersMenu({ offer }: { offer: AccountServersOffer }) {
	const { from, servers, chosen, toggle, file, left } = offer;
	const [open, setOpen] = useState(false);
	const count = servers.length;
	const along = servers.filter((server) => chosen.has(server.name));
	const keepOpen = (act: () => void) => (event: Event) => {
		event.preventDefault();
		act();
	};
	const title = left
		? count === 1
			? t("agents.servers.stayedOne", { account: from })
			: t("agents.servers.stayedMany", { account: from, count })
		: count === 1
			? t("agents.servers.stayOne", { account: from })
			: t("agents.servers.stayMany", { account: from, count });
	return (
		<>
			<DropdownMenuSeparator />
			{left?.notCopied.map(({ names, why }) => (
				<DropdownMenuLabel
					key={why}
					className="pl-7 text-xs font-normal break-words whitespace-normal text-destructive"
				>
					{t("agents.servers.notCopied", { names, account: left.to, why })}
				</DropdownMenuLabel>
			))}
			{count > 0 && (
				<DropdownMenuItem
					className="items-start"
					aria-expanded={open}
					onSelect={keepOpen(() => setOpen(!open))}
				>
					<span className="flex h-4 w-3 shrink-0 items-center">
						<DisclosureChevron open={open} />
					</span>
					<span className="flex min-w-0 flex-1 flex-col">
						<span className="text-xs break-words whitespace-normal">
							{title}
						</span>
						{!open && (
							<span
								className={cn(
									"text-meta text-muted-foreground",
									// What goes along is always said whole.
									along.length > 0
										? "break-words whitespace-normal"
										: "truncate",
								)}
							>
								{along.length > 0
									? t("agents.servers.along", { names: serverNames(along) })
									: serverNames(servers)}
							</span>
						)}
					</span>
				</DropdownMenuItem>
			)}
			{open && count > 0 && (
				<>
					<DropdownMenuLabel className="pt-0 pl-7 text-meta font-normal whitespace-normal text-muted-foreground">
						{left
							? t("agents.servers.fromNextStart")
							: t("agents.servers.tickToCopy")}
					</DropdownMenuLabel>
					{servers.map((server) => (
						<DropdownMenuCheckboxItem
							key={server.name}
							// The box stands in front, where an account's check is, and is
							// there before anything is ticked.
							className="items-start pr-2 *:data-[slot=dropdown-menu-checkbox-item-indicator]:hidden"
							checked={chosen.has(server.name)}
							disabled={left?.copying}
							onSelect={keepOpen(() => toggle(server))}
						>
							<TickBox ticked={chosen.has(server.name)} />
							<AccountServerText
								server={server}
								chosen={chosen.has(server.name)}
							/>
						</DropdownMenuCheckboxItem>
					))}
					{file && (
						<DropdownMenuItem onSelect={file.open}>
							<FileText />
							<span className="text-xs">
								{t("agents.servers.showIn", { file: file.name })}
							</span>
						</DropdownMenuItem>
					)}
				</>
			)}
			{left && open && count > 0 && (
				<DropdownMenuItem
					disabled={along.length === 0 || left.copying}
					onSelect={left.copy}
				>
					<CopyPlus />
					<span className="min-w-0 text-xs break-words whitespace-normal">
						{along.length === 1
							? t("agents.servers.copyOne", { account: left.to })
							: t("agents.servers.copyMany", {
									account: left.to,
									count: along.length,
								})}
					</span>
				</DropdownMenuItem>
			)}
			{left && (
				<DropdownMenuItem onSelect={left.close}>
					<span className="w-3 shrink-0" />
					<span className="min-w-0 text-xs break-words whitespace-normal">
						{t("agents.servers.leave", { account: from })}
					</span>
				</DropdownMenuItem>
			)}
		</>
	);
}
