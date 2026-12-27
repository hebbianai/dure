import { useEffect, useState } from "react";
import { isProviderModelSelection } from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { FormField } from "@/components/common/FormField";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import {
	DropdownMenuItem,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { SelectSeparator } from "@/components/ui/select";
import { SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";

/** The custom-model footer row's menu value. It has spaces, so no provider
 * model value (`isProviderModelSelection`) can equal it; a menu's
 * `onValueChange` checks for it before treating a value as a model. */
export const ENTER_MODEL_VALUE = "enter model name";

/** Model menu footer offering manual model ID entry when an older installed
 * program can't list models. Render last inside the menu. */
export function CustomModelMenuFooter({
	submenu = false,
	disabledReason,
	onSelect,
}: {
	submenu?: boolean;
	disabledReason?: string;
	onSelect?: () => void;
}) {
	if (submenu) {
		return (
			<>
				<DropdownMenuSeparator />
				<DropdownMenuItem
					className="text-muted-foreground"
					disabled={disabledReason !== undefined}
					title={disabledReason}
					onSelect={onSelect}
				>
					{t("agents.catalog.enterModelName")}
				</DropdownMenuItem>
			</>
		);
	}
	return (
		<>
			<SelectSeparator />
			<SelectOption
				value={ENTER_MODEL_VALUE}
				className="text-muted-foreground"
				disabled={disabledReason !== undefined}
				description={disabledReason}
			>
				{t("agents.catalog.enterModelName")}
			</SelectOption>
		</>
	);
}

/** Dialog for entering a model ID manually when an older installed program
 * can't list models. Empty input restores Auto (`null`); non-empty input is
 * validated against `isProviderModelSelection` before saving. */
export function CustomModelDialog({
	open,
	value,
	onOpenChange,
	onSave,
}: {
	open: boolean;
	value: string;
	onOpenChange: (open: boolean) => void;
	onSave: (value: string | null) => void;
}) {
	const [draft, setDraft] = useState(value);
	const [invalid, setInvalid] = useState(false);

	useEffect(() => {
		if (open) {
			setDraft(value);
			setInvalid(false);
		}
	}, [open, value]);

	const submit = () => {
		const trimmed = draft.trim();
		if (trimmed.length === 0) {
			onSave(null);
			onOpenChange(false);
			return;
		}
		if (!isProviderModelSelection(trimmed)) {
			setInvalid(true);
			return;
		}
		onSave(trimmed);
		onOpenChange(false);
	};

	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{t("agents.catalog.customModelTitle")}</DialogTitle>
					<DialogDescription>
						{t("agents.catalog.customModelDescription")}
					</DialogDescription>
				</DialogHeader>
				<FormField
					className="py-1"
					label={t("agents.chat.modelLabel")}
					error={
						invalid ? t("agents.catalog.customModelInvalid") : undefined
					}
				>
					<Input
						autoFocus
						value={draft}
						placeholder={t("agents.catalog.customModelPlaceholder")}
						maxLength={256}
						onChange={(event) => {
							setDraft(event.target.value);
							if (invalid) setInvalid(false);
						}}
						onKeyDown={(event) => {
							if (event.key === "Enter") submit();
						}}
					/>
				</FormField>
				<DialogActionFooter
					cancelLabel={t("common.cancel")}
					onCancel={() => onOpenChange(false)}
					confirmLabel={t("common.save")}
					onConfirm={submit}
				/>
			</DialogContent>
		</Dialog>
	);
}
