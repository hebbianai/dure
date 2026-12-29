// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { clockTime } from "@/lib/ui/moment";
import { WorkDigest } from "./WorkDigest";

afterEach(() => {
	cleanup();
	setLang("en");
});

it.each(["en", "ko"] as const)("shows one quiet Work digest line until the inbox is read in %s", async (lang) => {
	await ensureLangLoaded(lang);
	setLang(lang);
	const dueAtMs = new Date(2026, 4, 1, 14, 40).getTime();
	const time = clockTime(dueAtMs);
	const line = (count: number) => <WorkDigest count={count} dueAtMs={dueAtMs} />;
	const view = render(line(1));
	expect(view.getByRole("status").textContent).toBe(lang === "en"
		? `1 message waits for the next digest, by ${time}.`
		: `다음 묶음 알림에 메시지 1개가 기다리고 있습니다. ${time}까지.`);
	view.rerender(line(3));
	expect(view.getByRole("status").textContent).toBe(lang === "en"
		? `3 messages wait for the next digest, by ${time}.`
		: `다음 묶음 알림에 메시지 3개가 기다리고 있습니다. ${time}까지.`);
	view.rerender(line(0));
	expect(view.container.textContent).toBe("");
});
