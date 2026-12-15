/**
 * The phone's Settings screen with a fixture model, for design captures
 * (`settings.html`, #1749 slice 5): `&lang=en|ko` as the other pages, and
 * `&biometry=unavailable` for a device with no Face ID or Touch ID,
 * `&store=<version>|none` for what the App Store last listed (`store.ts`),
 * so "Update available" shows for a later version, and `&at=<row id>` to
 * scroll that row's section to the top.
 */
import "../src/styles.css";
import { DEFAULT_SETTINGS_PREFERENCES } from "../src/settingsPreferences";
import { renderSettingsScreen } from "../src/settingsView";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";
import { applyQaStore } from "./store";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
await applyQaStore(query);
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
			openLink: nothing,
			toggleHaptics: nothing,
			toggleApprovalBiometric: nothing,
			toggleAlertDetails: nothing,
		},
	),
);

// After the text size band is named and the rows laid out at it.
const at = query.get("at");
if (at) {
	setTimeout(() => {
		const section = document
			.querySelector(`.settings__row[data-row="${CSS.escape(at)}"]`)
			?.closest<HTMLElement>(".settings__section");
		if (!section) return;
		// Clear of the body's top fade, so the section's label reads.
		section.style.scrollMarginTop = "72px";
		section.scrollIntoView({ block: "start" });
	}, 600);
}
