import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS_PREFERENCES } from "./settingsPreferences";
import {
	renderSettingsScreen,
	type SettingsActions,
	type SettingsModel,
} from "./settingsView";

const nothing = () => {};
const actions: SettingsActions = {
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
};

function faceIdRow(biometry: SettingsModel["biometry"]): HTMLElement | null {
	const screen = renderSettingsScreen(
		{
			computers: ["MacBook Pro"],
			hosts: [],
			preferences: DEFAULT_SETTINGS_PREFERENCES,
			keyStripCount: 9,
			commandCount: 0,
			biometry,
			notificationPermission: "granted",
		},
		actions,
	);
	return screen.querySelector<HTMLElement>(
		'.settings__row[data-row="face-id"]',
	);
}

describe("the approval biometric row (#1749)", () => {
	/**
	 * Why the switch is off is what that row has to say, so its reason takes
	 * the row's width under the title at every Text Size, rather than what the
	 * title leaves beside it.
	 */
	it("puts the reason under the title when this device can't check its owner", () => {
		const row = faceIdRow("unavailable");
		expect(row?.getAttribute("aria-checked")).toBe("false");
		expect(row?.classList.contains("settings__row--stacked")).toBe(true);
		expect(
			row?.querySelector(".settings__row-detail")?.textContent,
		).toBeTruthy();
	});

	it("is a live switch, on by default, wherever the sheet can ask (#3572)", () => {
		for (const biometry of ["face", "touch", "passcode"] as const) {
			const row = faceIdRow(biometry) as HTMLButtonElement;
			expect(row.disabled).toBe(false);
			expect(row.getAttribute("aria-checked")).toBe("true");
		}
	});

	it("keeps a live switch on one line", () => {
		expect(
			faceIdRow("face")?.classList.contains("settings__row--stacked"),
		).toBe(false);
	});
});
