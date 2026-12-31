import { fireEvent, screen } from "@testing-library/react";
import { t } from "@/lib/i18n";

export function launchPill() {
	return screen.getByRole("button", { name: t("work.new.runSettings") });
}

/** Open the shared pill, leaving the menu at its first level. */
export function launchRow(name: string | RegExp) {
	if (!document.querySelector("[data-launch-row]")) {
		fireEvent.keyDown(launchPill(), { key: "Enter" });
	}
	return screen.getByRole("menuitem", { name });
}

export function openLaunchRow(row: HTMLElement | string) {
	fireEvent.keyDown(typeof row === "string" ? launchRow(row) : row, { key: "ArrowRight" });
}

export function closeLaunchMenu() {
	if (document.querySelector("[data-back]")) {
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
	}
	fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
}
