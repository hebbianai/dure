import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import { useStore } from "@/store";

/** Subscribe to rendered preferences; document drafts live with their file owner. */
export function useFileViewerPanelState() {
  return {
    autoSaveEnabled: useStore((state) => state.uiPrefs?.autoSaveFiles ?? DEFAULT_UI_PREFS.autoSaveFiles),
    minimap: useStore((state) => state.uiPrefs?.minimap ?? DEFAULT_UI_PREFS.minimap),
  };
}
