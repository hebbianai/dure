// The provider usage surfaces' store-wiring point (cluster wiring hook).
// Every global-store subscription the badge popovers and the settings detail
// need lives here; the components consume these hooks and keep rendering only.
// Each selector stays its own useStore subscription so rerender semantics
// match the previous inline wiring exactly.
import { agentUsesBackendLogins } from "@/lib/agents/agentAccountChoices";
import { activeAccount, agentAccount } from "@/lib/agents/providers";
import { currentLang } from "@/lib/i18n";
import {
	type ProviderUsageView,
	type UsageViewInput,
	usageSurface,
} from "@/lib/usage/providerUsageView";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { resolveSelectedProviderAccount } from "@/lib/usage/usageAccountMenuModel";
import { useStore } from "@/store";
import type { Provider } from "@/types";

/** Agent identities rendered beside authoritative runtime usage observations. */
export function useUsageAgents() {
	return useStore((state) => state.agents);
}

/** provider별 작업 중 에이전트 수 셀렉터 — 리터럴 분기 없이 매개변수화. */
const workingCountSelector =
	(provider: Provider) => (s: ReturnType<typeof useStore.getState>) =>
		s.agents.filter(
			(a) => a.provider === provider && s.agentActivity[a.id] === "working",
		).length;

/** Subscribed count of this provider's currently working agents. */
function useWorkingAgentCount(provider: Provider) {
	return useStore(workingCountSelector(provider));
}

/** 활성 계정을 구독으로 읽는다 — activeAccount()는 getState 기반이라 전환에
 *  반응하지 않는다(계정을 바꿔도 숫자가 그대로였던 원인 중 하나). */
export function useActiveAccount(provider: Provider) {
	const activeId = useStore((s) => s.activeAccounts[provider]);
	const accounts = useStore((s) => s.accounts);
	return resolveSelectedProviderAccount(accounts, provider, activeId);
}

/** The usage reports a provider's surfaces are drawn from. */
export type ProviderUsageReports = Pick<
	UsageViewInput,
	"u5" | "u24" | "nowSec" | "collector"
>;

/** A provider's active account's usage view, shared by the badge popover and
 *  the settings detail. */
export function useProviderUsageView(
	provider: UsageRefreshProvider,
	reports: ProviderUsageReports,
): ProviderUsageView {
	const working = useWorkingAgentCount(provider);
	const account = useActiveAccount(provider);
	return usageSurface(provider).view({
		...reports,
		working,
		account,
		language: currentLang(),
	});
}

/** Store wiring for the credential list — accounts, the provider's active
 *  credential, and the switch action. */
export function useProviderCredentialListState(provider: Provider) {
	const accounts = useStore((s) => s.accounts);
	const activeId = useStore((s) => s.activeAccounts[provider]);
	const setActiveAccount = useStore((s) => s.setActiveAccount);
	return { accounts, activeId, setActiveAccount };
}

const AGENT_PANEL_PREFIX = "agent:";

/** The focused pane's agent when it belongs to this provider, plus the
 *  active-account/accounts subscriptions the getState-based account
 *  resolution in UsageAccountRow depends on for rerenders. */
export function useUsageAccount(provider: Provider) {
	const paneAgent = useStore((s) => {
		const key = s.focusCtx?.key;
		const agent = key?.startsWith(AGENT_PANEL_PREFIX)
			? s.agents.find((a) => a.id === key.slice(AGENT_PANEL_PREFIX.length))
			: undefined;
		return agent?.provider === provider ? agent : undefined;
	});
	// 활성 계정 변화에도 반응해야 하므로 구독한다 (agentAccount는 getState 기반)
	useStore((s) => s.activeAccounts[provider]);
	useStore((s) => s.accounts);
	const project = useStore((s) =>
		s.projects.find(({ id }) => id === paneAgent?.projectId),
	);
	return {
		ofPane: paneAgent !== undefined,
		account: paneAgent
			? agentAccount(paneAgent, agentUsesBackendLogins(paneAgent, project))
			: activeAccount(provider),
	};
}
