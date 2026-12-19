import { useSyncExternalStore } from "react";

import {
	quickDispatchIntentsSnapshot,
	subscribeQuickDispatchIntents,
} from "./quickDispatchIntent";

/** The starts in the journal, as any window last wrote them. */
export const useQuickDispatchIntents = () =>
	useSyncExternalStore(subscribeQuickDispatchIntents, quickDispatchIntentsSnapshot);
