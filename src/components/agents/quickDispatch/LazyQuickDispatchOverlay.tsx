import { useEffect } from "react";
import { onQuickDispatchRequest } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useWorkNew } from "@/components/work/useWorkNew";
import { QuickDispatchNotices } from "./QuickDispatchNotices";

/** All existing New entrypoints open the same Work draft. */
export function LazyQuickDispatchOverlay() {
  const { show, open } = useWorkNew(false);
  useCatalogShortcuts("capture", [{ id: "quick-dispatch", yieldTo: ["terminal-first"], run: () => show() }]);
  useEffect(() => onQuickDispatchRequest(show), [show]);
  return <QuickDispatchNotices dialogOpen={open} />;
}
