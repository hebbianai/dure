import { formatMoment } from "@/lib/ui/moment";
import { useEffect, useState } from "react";
import { ExternalLink } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import {
	DropdownMenuItem,
	DropdownMenuSub,
	DropdownMenuSubTrigger,
	DropdownMenuSubContent,
	DropdownMenuRadioItem,
	DropdownMenuRadioGroup,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import {
	isUserCancelledExternalOpen,
	openExternalUrl,
} from "@/lib/platform/externalOpen";
import {
	cloudProvider,
	type CloudPlace,
	recentCloudEnvironments,
	type RecentEnvironment,
} from "@/lib/work/cloudPlace";
import type { Provider } from "@/types";

export function CloudEnvironmentPicker({
	place,
	provider,
	accountId,
	project,
	generation,
	onChange,
}: {
	place: CloudPlace;
	provider: Provider;
	accountId: string | null;
	project?: string;
	generation?: string;
	onChange(place: CloudPlace): void;
}) {
	const adapter = cloudProvider(provider);
	const cloud = adapter?.environments;
	const [draft, setDraft] = useState<string>();
	const [recent, setRecent] = useState<RecentEnvironment[]>([]);
	useEffect(() => {
		let current = true;
		setRecent([]);
		if (cloud && accountId && generation) {
			void recentCloudEnvironments(provider, accountId, generation).then(
				(items) => {
					if (current) setRecent(items);
				},
			);
		}
		return () => {
			current = false;
		};
	}, [provider, accountId, generation, cloud]);
	if (!adapter || (!cloud && !adapter.requiresProject)) return null;
	const label = adapter.requiresProject
		? t("work.cloud.remoteProject")
		: t("work.cloud.environment");
	const paste = adapter.requiresProject
		? t("work.cloud.remoteId")
		: t("work.cloud.paste");
	const saved = recent.find((item) => item.id === place.environmentId);
	const selected = adapter.requiresProject
		? (place.environmentId ?? t("work.cloud.paste"))
		: (saved?.project ??
			(place.environmentId
				? (project ?? t("work.cloud.custom"))
				: t("common.default")));
	const valid = draft !== undefined && adapter.validId(draft);
	const choose = (id: string) => {
		onChange(id ? { kind: "cloud", environmentId: id } : { kind: "cloud" });
		setDraft(undefined);
	};
	return (
		<DropdownMenuSub onOpenChange={() => setDraft(undefined)}>
			<DropdownMenuSubTrigger>
				<span className="flex-1">{label}</span>
				<span className="ml-3 max-w-40 truncate text-muted-foreground">
					{selected}
				</span>
			</DropdownMenuSubTrigger>
			<DropdownMenuSubContent className="min-w-52 max-w-72">
				{cloud && (
					<DropdownMenuRadioGroup
						value={place.environmentId ?? ""}
						onValueChange={choose}
					>
						<DropdownMenuRadioItem value="">
							{t("common.default")}
						</DropdownMenuRadioItem>
						{recent.map(({ id, project, at }) => (
							<DropdownMenuRadioItem key={id} value={id}>
								<span className="truncate">{project}</span>
								<span className="ml-auto text-muted-foreground">
									{formatMoment("date", { month: "short", day: "numeric" }, at)}
								</span>
							</DropdownMenuRadioItem>
						))}
					</DropdownMenuRadioGroup>
				)}
				{draft === undefined ? (
					<DropdownMenuItem
						onSelect={(event) => {
							event.preventDefault();
							setDraft("");
						}}
					>
						{paste}
					</DropdownMenuItem>
				) : (
					<div className="space-y-1 p-1">
						<div className="flex items-center gap-1">
							<Input
								ref={(input) => {
									input?.focus();
								}}
								aria-label={paste}
								placeholder={paste}
								className="h-7 text-xs"
								value={draft}
								autoComplete="off"
								spellCheck={false}
								onChange={(event) =>
									setDraft(
										adapter.requiresProject
											? event.target.value
											: event.target.value.trim(),
									)
								}
								onKeyDown={(event) => {
									if (event.key === "Escape") return;
									event.stopPropagation();
									if (event.key === "Enter") {
										event.preventDefault();
										if (valid) choose(draft);
									}
								}}
							/>
							<Button
								type="button"
								size="sm"
								disabled={!valid}
								onClick={() => choose(draft)}
							>
								{t("common.done")}
							</Button>
						</div>
						{draft && !valid && (
							<p role="alert" className="text-meta text-status-warn">
								{adapter.requiresProject ? paste : t("work.cloud.invalidId")}
							</p>
						)}
					</div>
				)}
				{cloud && (
					<>
						<DropdownMenuSeparator />
						<DropdownMenuItem
							onSelect={() => {
								void openUrl(cloud.setup).catch((error) => {
									if (!isUserCancelledExternalOpen(error))
										void openExternalUrl(cloud.settings);
								});
							}}
						>
							{t("work.cloud.setup")}{" "}
							<ExternalLink className="size-3" aria-hidden="true" />
						</DropdownMenuItem>
					</>
				)}
			</DropdownMenuSubContent>
		</DropdownMenuSub>
	);
}
