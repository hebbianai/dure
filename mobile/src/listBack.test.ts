import { describe, expect, it, vi } from "vitest";
import { t } from "./i18n";
import { listBack } from "./listBack";

describe("listBack", () => {
	it("is a plain back while nothing waits on the list", () => {
		const back = vi.fn();
		const button = listBack(back);
		expect(button.getAttribute("aria-label")).toBe(t("뒤로"));
		expect(button.querySelector(".list-back__count")).toBeNull();
		button.click();
		expect(back).toHaveBeenCalledOnce();
	});

	it("counts what waits on the list beside its chevron, and says so", () => {
		const button = listBack(() => {}, 3, "icon-tap session__back");
		expect(button.querySelector(".list-back__count")?.textContent).toBe("3");
		expect(button.getAttribute("aria-label")).toBe(t("work.back.waiting", { n: 3 }));
		expect([...button.classList]).toEqual(["icon-tap", "session__back", "list-back--waiting"]);
	});
});
