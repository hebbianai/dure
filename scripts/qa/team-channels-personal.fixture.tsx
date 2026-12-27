// The person's personal workspace (#2651) in the Channels view, and its
// switch in Settings, over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `start` (the default) is its first page on a
// computer that runs a few agents, one of them in a server's project;
// `start-none` is that page on one with no agents yet; `start-many` is it
// on one that runs forty, whose list scrolls on its own; `channel` is a
// channel its person made with two agents, who have posted; `members` is
// that channel's members with Add agents open; `settings` is Settings →
// Workspaces with the workspace on and team chat off.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { TeamSpaceRoot } from "@/components/team/TeamSpaceRoot";
import { TeamWorkspacesSettings } from "@/components/team/flows/TeamWorkspacesSettings";
import { setLang, t } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { conversationKey } from "@/lib/team/teamModel";
import { TeamChannelsQaRoot } from "@/qa/teamChannels";
import { useStore } from "@/store";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "start";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
/** This computer's backend with the personal workspace on and team chat
 * offered and off, as `hub/personal.rs` and `hub/commands.rs` answer. */
bridge.invoke = (cmd, args) => {
	const asked = args as { operation?: string } | undefined;
	switch (cmd) {
		case "hub_team_space":
			return Promise.resolve({ offered: true, link: false, hosted: 0 });
		case "hub_personal":
			if (asked?.operation === "status")
				return Promise.resolve({
					schemaVersion: 1,
					personal: { on: true, organizationId: "o-personal", person: "p-mina" },
				});
			if (asked?.operation === "agents") return Promise.resolve({ schemaVersion: 1, agents: [] });
			// Nothing new comes.
			return new Promise(() => {});
		case "plugin:team|workspaces":
		case "plugin:team|joins":
		case "hub_team_list":
		case "hub_team_forgettable":
		case "hub_devices":
			return Promise.resolve([]);
		default:
			return canned(cmd, args);
	}
};

/** That channel's members, with Add agents open. */
function MembersOpen() {
	useEffect(() => {
		useChannelsView.getState().openPanel({ kind: "members", conversation: conversationKey("o-personal", "c-launch") });
		const add = () =>
			[...document.querySelectorAll("button")].find((button) => button.textContent === t("team.personal.addAgents"));
		const timer = setInterval(() => {
			const button = add();
			if (!button) return;
			clearInterval(timer);
			button.click();
		}, 20);
		return () => clearInterval(timer);
	}, []);
	return <TeamChannelsQaRoot scenario="personal-channel" />;
}

function Scene() {
	switch (scene) {
		case "start-none":
			return <TeamChannelsQaRoot scenario="empty" />;
		case "start-many":
			return <TeamChannelsQaRoot scenario="personal-many" />;
		case "channel":
			return <TeamChannelsQaRoot scenario="personal-channel" />;
		case "members":
			return <MembersOpen />;
		case "settings":
			return (
				<TeamSpaceRoot>
					<div style={{ width: 640, padding: 24 }}>
						<TeamWorkspacesSettings onClose={() => {}} />
					</div>
				</TeamSpaceRoot>
			);
		default:
			return <TeamChannelsQaRoot scenario="personal" />;
	}
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<Scene />);
