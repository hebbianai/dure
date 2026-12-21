// QuickMessageShortcutSetting's store wiring (#3098): the saved key, what the
// native side says about it, and whether it is also one of the app's own
// shortcuts.
import { useEffect, useMemo } from "react";
import {
	chooseQuickMessageShortcut,
	followQuickMessageShortcutState,
	savedShortcutAnswer,
	useQuickMessageShortcutState,
} from "@/lib/quickMessage/quickMessageShortcut";
import { conflictsWithAppShortcut } from "@/lib/quickMessage/systemShortcut";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";

export function useQuickMessageShortcutSetting() {
	const accelerator = useStore((s) => s.quickMessageShortcut);
	const overrides = useStore((s) => s.shortcutOverrides);
	const native = useQuickMessageShortcutState((s) => s.native);
	const platform = useMemo(() => detectDesktopPlatform(), []);
	// Settings may be in any full window: each reads what the native side holds.
	useEffect(() => followQuickMessageShortcutState(), []);
	const conflict = useMemo(
		() => accelerator !== null && conflictsWithAppShortcut(accelerator, overrides, platform),
		[accelerator, overrides, platform],
	);
	// Null while the native side hasn't answered for the saved key: the row
	// then claims nothing.
	const state = savedShortcutAnswer(accelerator, native);
	return { accelerator, state, conflict, platform, choose: chooseQuickMessageShortcut };
}
