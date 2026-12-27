// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { currentLang, ensureLangLoaded, setLang } from "@/lib/i18n";
import {
	accountMenuLimit,
	accountMenuLimitDescription,
} from "@/lib/usage/accountMenuLimit";
import { CLOCK, formatMomentIn } from "@/lib/ui/clockMoment";
import { momentLabel } from "@/lib/ui/moment";
import { registeredLoginMeter } from "@/lib/usage/accountUsageMeter";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { LANGUAGES } from "@/locales/languages";
import { servedLogin } from "@/test/loginUsageFixture";
import { AccountMenuLabel } from "./AccountMenuLabel";

const original = currentLang();
beforeEach(() => setLang("en"));
afterEach(() => {
	cleanup();
	setLang(original);
});

const now = new Date(2026, 4, 4, 11).getTime() / 1000;
const tuesday = new Date(2026, 4, 5, 9).getTime() / 1000;
const thursday = new Date(2026, 4, 7, 15).getTime() / 1000;
function show(windows: Omit<Parameters<typeof servedLogin>[1], "capturedAt">) {
	const login = servedLogin("team", { capturedAt: now, ...windows });
	const meter = registeredLoginMeter(parseLoginUsage(login.usage), now, "opus");
	const limit = accountMenuLimit(meter, now);
	const { container } = render(<AccountMenuLabel label="Team" limit={limit} />);
	const rows = [
		...container.querySelectorAll(
			'[data-slot="account-menu-detail"], [data-slot="account-menu-separate-limit"]',
		),
	];
	const whole = [...container.querySelectorAll(".whitespace-nowrap")].map(
		(node) => node.textContent,
	);
	return { rows, whole, description: accountMenuLimitDescription(limit) };
}

it("leads with the last full window in the menu and its description, keeping the other rows in order", () => {
	const { rows, description } = show({
		weekly: { usedPercent: 100, resetsAt: tuesday },
		modelWeekly: [
			{ model: "Sonnet", usedPercent: 12, resetsAt: tuesday },
			{ model: "Opus", usedPercent: 100, resetsAt: thursday },
		],
	});
	const first = "Weekly · Opus · full until Thu 3:00 PM";
	expect(rows.map((row) => row.textContent)).toEqual([
		`${first}100%`,
		"Resets in 22 hr100%",
		"Weekly · Sonnet · resets in 22 hr12%",
	]);
	expect(description.startsWith(first)).toBe(true);
	expect(
		rows.flatMap((row) =>
			[...row.querySelectorAll(".text-status-warn")].map(
				(node) => node.textContent,
			),
		),
	).toEqual(["full until Thu 3:00 PM"]);
});

// Node versions name the Korean half of the day differently.
const koreanClock = formatMomentIn("ko", "clock", CLOCK, tuesday * 1000);
it.each([
	["en", "Weekly · full until Tue 9:00 AM", "Tue 9:00 AM"],
	["ko", `주간 · 한도 소진, 화 ${koreanClock}까지`, `화 ${koreanClock}`],
	["ja", "週間 · 上限到達、火 9:00まで", "火 9:00"],
	["zh", "每周 · 已达上限，周二 09:00 重置", "周二 09:00"],
] as const)(
	"keeps the weekday and clock together in %s",
	async (lang, phrase, time) => {
		await ensureLangLoaded(lang);
		setLang(lang);
		const { rows, whole } = show({
			weekly: { usedPercent: 100, resetsAt: tuesday },
		});
		expect(rows[0]?.textContent).toBe(`${phrase}100%`);
		expect(whole).toContain(time);
	},
);

it.each(LANGUAGES)(
	"keeps each general and model duration part whole in $id without reordering free windows",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		const { rows, whole } = show({
			weekly: { usedPercent: 8, resetsAt: now + 130 * 60 },
			modelWeekly: [{ model: "Opus", usedPercent: 27, resetsAt: thursday }],
		});
		expect(rows.map((row) => row.lastElementChild?.textContent)).toEqual([
			"8%",
			"27%",
		]);
		const unit = (value: number, unit: string) =>
			new Intl.NumberFormat(id, {
				style: "unit",
				unit,
				unitDisplay: "short",
			}).format(value);
		expect(whole).toEqual([
			unit(2, "hour"),
			unit(10, "minute"),
			unit(3, "day"),
			unit(4, "hour"),
		]);
	},
);

it("keeps a quota's period and duration together even without a general window", () => {
	const { whole } = show({
		groupWindows: [
			{
				group: "Gemini",
				window: "5h",
				usedPercent: 32,
				resetsAt: now + 130 * 60,
			},
		],
	});
	expect(whole).toEqual(["5 hours", "2 hr", "10 min"]);
});

it("keeps the times of past resets whole, including windows that reset together", () => {
	const earlier = now - 86400;
	const { whole } = show({
		resetWindows: [
			{ kind: "weekly", resetAt: earlier },
			{ kind: "modelWeekly", name: "Opus", resetAt: earlier },
			{ kind: "modelWeekly", name: "Sonnet", resetAt: now - 3600 },
		],
	});
	expect(whole).toEqual(
		[earlier, now - 3600].map((sec) => momentLabel(sec * 1000, now * 1000)),
	);
});

it("moves a full quota group beside general usage to the front only once", () => {
	const { rows, whole } = show({
		weekly: { usedPercent: 8, resetsAt: tuesday },
		groupWindows: [
			{
				group: "Opus models",
				window: "5h",
				usedPercent: 100,
				resetsAt: now + 7200,
			},
		],
	});
	expect(rows.map((row) => row.textContent)).toEqual([
		"5 hours · Opus models · full until 1:00 PM100%",
		"Resets in 22 hr8%",
	]);
	expect(whole).toEqual(["5 hours", "1:00 PM", "22 hr"]);
});
