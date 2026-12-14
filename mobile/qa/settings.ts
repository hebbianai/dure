import "../src/styles.css";
import { loadSettingsPreferences } from "../src/settingsPreferences";
import { renderSettingsScreen } from "../src/settingsView";
import { applyQaLanguage } from "./language";
import { applyQaStore } from "./store";

// The real Settings screen over a fixed model. `&lang=en|ko` sets the
// phone's language and `&store=<version>|none` what the App Store last
// listed (`store.ts`), so "Update available" shows for a later version.
const query = new URLSearchParams(location.search);
applyQaLanguage(query);
await applyQaStore(query);
const nothing = () => {};
document.getElementById("settings-qa")?.replaceChildren(
	renderSettingsScreen(
		{
			computers: ["QA Mac"],
			hosts: ["Loopback lab"],
			preferences: loadSettingsPreferences(),
			keyStripCount: 8,
			commandCount: 0,
			biometry: "face",
			notificationPermission: "granted",
		},
		{
			back: nothing,
			openComputers: nothing,
			openHosts: nothing,
			resetDevice: nothing,
			openLanguage: nothing,
			openNotifications: nothing,
			openFontSize: nothing,
			openScroll: nothing,
			clearCommands: nothing,
			openKeyStrip: nothing,
			openLink: nothing,
			toggleHaptics: nothing,
			toggleApprovalBiometric: nothing,
			toggleAlertDetails: nothing,
		},
	),
);
