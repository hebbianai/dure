// The real Work list, New run provider control and pane headers, with every
// catalog provider. No sessions run; the browser runner supplies canned IPC.
import { createRoot } from "react-dom/client";
import { DockviewReact } from "dockview-react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { PaneChrome } from "@/components/workspace/PaneChrome";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { PROVIDERS, PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { setLang } from "@/lib/i18n";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import "dockview-react/dist/styles/dockview.css";
import "@/index.css";

setLang("en");
const agents = PROVIDER_IDS.map((provider) => managedAgentFixture({
	id: `colour-${provider}`,
	name: PROVIDERS[provider].label,
	displayName: PROVIDERS[provider].label,
	nameSupplied: true,
	sessionId: `session-${provider}`,
	provider,
	projectId: "colours",
}));
useStore.setState({
	agents,
	projects: [{ id: "colours", name: "Dure", path: "/fixture/dure", kind: "local", isRepo: true }],
	uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
});
useWorkConversationStore.setState({ all: true });
useAgentAttention.setState({
	displayStates: Object.fromEntries(agents.map((agent) => [agent.id, "working"])),
});
const empty = () => null;
const root = document.getElementById("root");
if (root) createRoot(root).render(
	<main className="p-6 text-foreground">
		<h1 className="mb-4 text-lg font-medium">Provider marks</h1>
		<div className="grid grid-cols-3 gap-6">
			<WorkConversationList className="h-[1300px] bg-sidebar" />
			<section>
				<h2 className="mb-3 text-sm font-medium">New run line</h2>
				{PROVIDER_IDS.map((provider) => (
					<div key={provider} className="flex h-12 items-center gap-2">
						<SelectField value={provider} aria-label={`Provider: ${PROVIDERS[provider].label}`} leadingIcon={<ProviderGlyph provider={provider} />} className="w-48">
							<SelectOption value={provider}>{PROVIDERS[provider].label}</SelectOption>
						</SelectField>
					</div>
				))}
			</section>
			<section>
				<h2 className="mb-3 text-sm font-medium">Chat headers</h2>
				{agents.map((agent) => (
					<div key={agent.id} className="h-12">
						<DockviewReact className="dockview-theme-abyss" components={{ agent: empty }} singleTabMode="fullwidth" defaultTabComponent={PaneChrome} onReady={({ api }) => {
							api.addPanel({ id: `agent:${agent.id}`, component: "agent", title: agent.displayName, params: { agentRef: { agentId: agent.id } } });
						}} />
					</div>
				))}
			</section>
		</div>
		<section data-status-review className="mt-4 flex items-center gap-6 text-sm">
			{([undefined, "working", "blocked", "blocked"] as const).map((activity, index) => (
				<div key={`${activity}-${index}`} className="flex items-center gap-2">
					<AgentActivityGlyph provider="claude" activity={activity} unread={index === 3} size={14} />
					{["Claude · resting", "Claude · working", "Claude · needs you", "Claude · needs you, unread"][index]}
				</div>
			))}
			<div className="flex items-center gap-2 rounded-md bg-glass-tint-selected p-2">
				<AgentActivityGlyph provider="claude" activity="blocked" size={14} />
				Claude · selected
			</div>
		</section>
	</main>,
);
