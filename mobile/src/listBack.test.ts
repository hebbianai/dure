import { describe, expect, it, vi } from "vitest";
import { t } from "./i18n";
import { backButton, countListBack, listBack } from "./listBack";

describe("backButton", () => {
	it("builds a plain chevron back without the list-back class", () => {
		const back = vi.fn();
		const button = backButton(back, "icon-tap session__back");
		expect(button.getAttribute("aria-label")).toBe(t("뒤로"));
		expect([...button.classList]).toEqual(["icon-tap", "session__back"]);
		expect(button.querySelector(".list-back__count")).toBeNull();
		button.click();
		expect(back).toHaveBeenCalledOnce();
	});
});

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
		expect([...button.classList]).toEqual(["icon-tap", "session__back", "list-back", "list-back--waiting"]);
	});

	it("changes its count in place as the list changes, back to a plain back at none", () => {
		const button = listBack(() => {}, 1);
		countListBack(button, 12);
		expect([...button.querySelectorAll(".list-back__count")].map((count) => count.textContent)).toEqual(["12"]);
		expect(button.getAttribute("aria-label")).toBe(t("work.back.waiting", { n: 12 }));
		countListBack(button, 0);
		expect(button.querySelector(".list-back__count")).toBeNull();
		expect(button.classList.contains("list-back--waiting")).toBe(false);
		expect(button.getAttribute("aria-label")).toBe(t("뒤로"));
	});
});
