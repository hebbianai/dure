import { fireEvent, screen, within } from "@testing-library/react";
import { t } from "@/lib/i18n";

/** The button at the end of the Work side panel's row (#4129); it names the
 * view of its menu that is open. */
export const sideMore = (aside: HTMLElement) =>
	within(aside).getByRole("button", { name: new RegExp(`^${t("work.side.more")}(: |$)`) });

/** Opens one of the views behind it, or presses one of its actions. */
export function chooseFromSideMore(aside: HTMLElement, name: string) {
	const button = sideMore(aside);
	const label = button.getAttribute("aria-label") ?? "";
	fireEvent.keyDown(button, { key: "Enter" });
	const menu = within(screen.getByRole("menu", { name: label }));
	fireEvent.click(menu.queryByRole("menuitemradio", { name }) ?? menu.getByRole("menuitem", { name }));
}
