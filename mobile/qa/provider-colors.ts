// The phone's real home list, nine providers per page for simulator captures.
import "../src/styles.css";
import { PROVIDER_IDS, PROVIDERS } from "@/lib/agents/providerCatalog";
import { type CensusModel, renderHomeScreen } from "../src/censusView";
import type { HubProbeSession } from "../src/ipc";
import { applyQaLanguage } from "./language";

applyQaLanguage(new URLSearchParams("lang=en"));
const page = Number(new URLSearchParams(location.search).get("page") ?? 0);
const providers = PROVIDER_IDS.slice(page * 9, page * 9 + 9);
const sessions: HubProbeSession[] = providers.map((provider, index) => ({
	session_id: provider,
	session_name: PROVIDERS[provider].label,
	workspace_id: "colours",
	session_class: "standalone",
	lifecycle: "ready",
	provider_id: provider,
	runner_principal: "qa",
	runner_instance: "qa",
	channel_epoch: "qa",
	host_instance_id: "qa",
	terminal_epoch: "qa",
	capabilities: [],
	ready: true,
	box_id: "qa",
	box_label: "QA Mac",
	presentation: {
		kind: "agent",
		provider,
		projectName: "Dure",
		displayState: index % 3 === 0 ? "working" : "waiting",
	},
}));
const model: CensusModel = {
	census: [],
	hubs: [{ hubId: "qa", hubLabel: "QA Mac", reachable: true, sessions }],
	layout: {
		desktop_order: ["Dure"],
		placements: Object.fromEntries(
			sessions.map((session, order) => [
				session.session_id,
				{ desktop: "Dure", project: "Dure", order },
			]),
		),
	},
	failures: [],
	busy: false,
	emptyMessage: "",
};
const noop = () => {};
document.getElementById("provider-colors")?.append(
	renderHomeScreen(model, {
		open: noop,
		selectDesktop: noop,
		pair: noop,
		settings: noop,
		refresh: noop,
		hold: noop,
	}),
);
