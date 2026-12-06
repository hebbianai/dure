import { SelectSeparator } from "@/components/ui/select";
import { SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";
import { MENU_LABEL_CLASS } from "@/lib/ui/menuSurface";

/** The footer row's menu value. It has spaces, so no provider model value
 * (`isProviderModelSelection`) can equal it; a menu's `onValueChange` checks
 * for it before treating a value as a model. */
export const CHECK_FOR_UPDATES_VALUE = "check for Dure updates";

/** The model menu's footer when a model needs a newer Chat runtime: what this
 * Chat runs, and an update check. The runtime ships with Dure, so updating
 * Dure is the fix. Render it last inside the menu. */
export function ModelRuntimeFooter({ note }: { note: string }) {
	return (
		<>
			<SelectSeparator />
			<p className={MENU_LABEL_CLASS}>{note}</p>
			<SelectOption
				value={CHECK_FOR_UPDATES_VALUE}
				className="text-muted-foreground"
			>
				{t("settings.general.appUpdates.check")}
			</SelectOption>
		</>
	);
}
