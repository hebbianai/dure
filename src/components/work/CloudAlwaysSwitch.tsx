import { useEffect, useState } from "react";
import { DropdownMenuCheckboxItem } from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { allowCloudUse, takeBackCloudUse } from "@/lib/ipc/dureCloudUse";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { CLOUDS_IN_USE, type CloudChoice } from "@/lib/work/cloudPlace";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { Provider } from "@/types";
import { UncutText } from "./UncutText";

/** Makes "if possible" the repository's own, for the starts after this one
 * too. Only the main window can write that yes. */
export function CloudAlwaysSwitch({
	choice,
	provider,
	onChanged,
}: {
	choice: CloudChoice | undefined;
	provider: Provider;
	onChanged(): Promise<void>;
}) {
	const [keeps, setKeeps] = useState(false);
	const [saving, setSaving] = useState(false);
	useEffect(() => {
		let current = true;
		void backendSupports(BACKEND_FEATURES.cloudUseAllowed).then(
			(supported) => current && setKeeps(supported),
			() => {},
		);
		return () => {
			current = false;
		};
	}, []);
	if (!choice || !keeps || !isMainWindow()) return null;
	const { repository, clouds } = choice;
	const on = clouds.includes(provider);
	const change = async () => {
		setSaving(true);
		try {
			await (on ? takeBackCloudUse(repository) : allowCloudUse(repository, CLOUDS_IN_USE));
			await onChanged();
		} catch (error) {
			showErrorToast(t("settings.cloudPush.failed", { error: errorMessage(error) }));
		} finally {
			setSaving(false);
		}
	};
	return (
		<DropdownMenuCheckboxItem
			className="items-start"
			checked={on}
			disabled={saving}
			onSelect={(event) => {
				event.preventDefault();
				void change();
			}}
		>
			<span className="flex min-w-0 flex-col pr-6 whitespace-normal [overflow-wrap:anywhere]">
				<span>
					<UncutText text={t("work.place.always", { repository })} whole={[repository]} />
				</span>
				<span className="text-meta text-muted-foreground">{t("work.place.alwaysDesc")}</span>
			</span>
		</DropdownMenuCheckboxItem>
	);
}
