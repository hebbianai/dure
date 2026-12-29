import { open as openFolderDialog } from "@tauri-apps/plugin-dialog";
import { t } from "@/lib/i18n";
import { ChooseAnotherFolder } from "./registerBackendProject";

/** The project folder the person picks in the system's picker, once `use`
 * takes it. "Choose another folder" opens the picker again, as long as it is
 * `wanted`; closing the picker ends it with nothing. */
export async function pickProjectFolder<T>(
	use: (directory: string) => Promise<T>,
	{ defaultPath, wanted }: { defaultPath?: string; wanted?: () => boolean } = {},
): Promise<T | undefined> {
	while (wanted?.() ?? true) {
		const directory: unknown = await openFolderDialog({
			directory: true,
			multiple: false,
			defaultPath,
			title: t("common.chooseWorkingFolder"),
		});
		if (typeof directory !== "string" || !directory) return undefined;
		try {
			return await use(directory);
		} catch (error) {
			if (!(error instanceof ChooseAnotherFolder)) throw error;
		}
	}
	return undefined;
}
