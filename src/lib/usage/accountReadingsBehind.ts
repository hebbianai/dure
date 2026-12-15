import {
	accountUsageCheckBehind,
	type UsageRecentReport,
	usageRefresh,
} from "@/lib/ipc";
import type { Provider } from "@/types";
import { isCheckedProvider } from "./accountUsageProfiles";
import type { UsageRefreshProvider } from "./recentUsageClient";

/** Whether a provider's account readings are behind the app's account usage
 * check's schedule, as after the computer slept through a check: then the
 * place that shows them checks again. False when the app cannot say. */
export async function accountReadingsBehind(
	provider: UsageRefreshProvider,
): Promise<boolean> {
	try {
		return (await accountUsageCheckBehind(provider)) === true;
	} catch {
		return false;
	}
}

/** The 5-hour report after the check reads the provider's accounts again,
 * when their readings are behind its schedule; null when they are not or the
 * check does not read that provider. A refresh already running is shared. */
export async function refreshWhenBehind(
	provider: Provider,
): Promise<UsageRecentReport | null> {
	if (!isCheckedProvider(provider) || !(await accountReadingsBehind(provider)))
		return null;
	return (await usageRefresh(provider)).fiveHours;
}
