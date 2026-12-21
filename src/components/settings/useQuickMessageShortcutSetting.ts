// QuickMessageShortcutSetting's store wiring (#3098): the saved key, the
// native side's last answer about it in this window, and whether it is also
// one of the app's own shortcuts.
import { useCallback, useMemo } from "react";
import { applyQuickMessageShortcut, useQuickMessageShortcutAnswer } from "@/lib/quickMessage/quickMessageShortcut";
import { conflictsWithAppShortcut } from "@/lib/quickMessage/systemShortcut";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";

export function useQuickMessageShortcutSetting() {
	const accelerator = useStore((s) => s.quickMessageShortcut);
	const save = useStore((s) => s.setQuickMessageShortcut);
	const overrides = useStore((s) => s.shortcutOverrides);
	const last = useQuickMessageShortcutAnswer((s) => s.last);
	const platform = useMemo(() => detectDesktopPlatform(), []);
	const conflict = useMemo(
		() => accelerator !== null && conflictsWithAppShortcut(accelerator, overrides, platform),
		[accelerator, overrides, platform],
	);
	/** Saves the person's key (null: none) and asks the native side here too,
	 * so the row shows its answer whichever full window Settings is in. */
	const choose = useCallback(
		(next: string | null) => {
			save(next);
			void applyQuickMessageShortcut(next);
		},
		[save],
	);
	// An answer about another key says nothing of this one.
	const state = last && last.accelerator === accelerator ? last.state : null;
	return { accelerator, state, conflict, platform, choose };
}
