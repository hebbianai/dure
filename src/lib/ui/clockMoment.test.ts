import { expect, it } from "vitest";
import { momentLabelIn, unbrokenMomentIn } from "@/lib/ui/clockMoment";

it.each(["en", "es", "fr", "ja", "ko", "pt", "zh"])("leaves no place to break a time in %s, and changes nothing a person reads", (language) => {
	const now = new Date(2026, 11, 29, 9, 0).getTime();
	for (const ahead of [5 * 3_600_000, 3 * 86_400_000, 30 * 86_400_000]) {
		const label = unbrokenMomentIn(language, now + ahead, now);
		expect(label).not.toMatch(/ |[\u3040-\u30ff\u4e00-\u9fff\uac00-\ud7af][^\u2060]/);
		expect(label).not.toMatch(/^\u2060|\u2060$/);
		expect(label.replace(/\u2060/g, "").replace(/\u00a0/g, " ")).toBe(
			momentLabelIn(language, now + ahead, now).replace(/\u00a0/g, " "),
		);
	}
});
