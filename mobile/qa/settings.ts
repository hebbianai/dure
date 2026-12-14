/**
 * The phone's Settings screen with a fixture model, for design captures
 * (`settings.html`, #1749 slice 5): `&lang=en|ko` as the other pages, and
 * `&biometry=unavailable` for a device with no Face ID or Touch ID.
 */
import "../src/styles.css";
import { DEFAULT_SETTINGS_PREFERENCES } from "../src/settingsPreferences";
import { renderSettingsScreen } from "../src/settingsView";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();

const nothing = () => {};
document.querySelector("#root")?.replaceChildren(
	renderSettingsScreen(
		{
			computers: ["MacBook Pro", "Studio"],
			hosts: ["build-server"],
			preferences: DEFAULT_SETTINGS_PREFERENCES,
			keyStripCount: 9,
			commandCount: 12,
			biometry: query.get("biometry") === "unavailable" ? "unavailable" : "face",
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
			openHelp: nothing,
			sendFeedback: nothing,
			toggleHaptics: nothing,
			toggleApprovalBiometric: nothing,
			toggleAlertDetails: nothing,
		},
	),
);
