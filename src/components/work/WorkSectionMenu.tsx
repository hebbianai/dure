import { FolderInput, Plus } from "lucide-react";
import { useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { FormField } from "@/components/common/FormField";
import {
	ContextMenuItem,
	ContextMenuRadioGroup,
	ContextMenuRadioItem,
	ContextMenuSeparator,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { sectionName } from "@/lib/work/workSections";

export function WorkSectionMenu({
	names,
	current,
	move,
	create,
}: {
	names: readonly string[];
	current?: string;
	move(name: string): void;
	create(): void;
}) {
	return (
		<ContextMenuSub>
			<ContextMenuSubTrigger>
				<FolderInput /> {t("work.row.section")}
			</ContextMenuSubTrigger>
			<ContextMenuSubContent className="max-h-[var(--radix-context-menu-content-available-height)] min-w-44 max-w-72 overflow-y-auto">
				<ContextMenuRadioGroup value={current ?? ""} onValueChange={move}>
					<ContextMenuRadioItem value="">{t("work.row.ungrouped")}</ContextMenuRadioItem>
					{names.map((name) => (
						<ContextMenuRadioItem key={name} value={name}>
							<span className="whitespace-normal [overflow-wrap:anywhere]">{name}</span>
						</ContextMenuRadioItem>
					))}
				</ContextMenuRadioGroup>
				<ContextMenuSeparator />
				<ContextMenuItem onSelect={() => window.setTimeout(create, 0)}>
					<Plus /> {t("work.row.create")}…
				</ContextMenuItem>
			</ContextMenuSubContent>
		</ContextMenuSub>
	);
}

/** Mounted outside the menu so closing the submenu can give the field focus. */
export function WorkSectionDialog({
	move,
	close,
	confirmLabel,
}: {
	move(name: string): void;
	close(): void;
	confirmLabel?: string;
}) {
	const [draft, setDraft] = useState("");
	const name = sectionName(draft);
	const submit = () => {
		if (!name) return;
		move(name);
		close();
	};
	return (
		<Dialog open onOpenChange={(open) => { if (!open) close(); }}>
			<DialogContent className="sm:max-w-sm" aria-describedby={undefined}>
				<DialogHeader>
					<DialogTitle>{t("work.row.create")}</DialogTitle>
				</DialogHeader>
				<FormField label={t("work.row.sectionName")}>
					<Input
						autoFocus
						maxLength={80}
						value={draft}
						onChange={(event) => setDraft(event.target.value)}
						onKeyDown={(event) => {
							if (event.key === "Enter" && !event.nativeEvent.isComposing) submit();
						}}
					/>
				</FormField>
				<DialogActionFooter
					onCancel={close}
					confirmLabel={confirmLabel ?? t("work.row.move")}
					disabled={!name}
					onConfirm={submit}
				/>
			</DialogContent>
		</Dialog>
	);
}
