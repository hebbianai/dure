import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { limitNoticeMessage } from "@/lib/agents/accountLimitNotice";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { LimitNotice } from "@/lib/ipc/dureAgentNotices";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { limitAlertCopy } from "./limitAlert";
import { DEFAULT_SETTINGS_PREFERENCES } from "./settingsPreferences";

/** What the phone's extension is tested with too (`limit_alert.rs`): the
 * mirror each language writes, and the alerts it words from the facts, at
 * nine hours past UTC. */
interface Table {
	readonly offsetHours: number;
	readonly nowMs: number;
	readonly languages: Record<
		"en" | "ko",
		{
			readonly copy: unknown;
			readonly moments: readonly [atMs: number, shown: string][];
			readonly alerts: readonly {
				readonly count: number;
				readonly facts: {
					readonly account?: string;
					readonly window: LimitNotice["window"];
					readonly scope?: { readonly name?: string };
					readonly resets_at_ms?: number;
					readonly waiting?: number;
				};
				readonly body: string;
			}[];
		}
	>;
}

const table = JSON.parse(
	readFileSync(resolve(__dirname, "../src-tauri/testdata/limit-alert-v1.json"), "utf8"),
) as Table;

const zone = process.env.TZ;

beforeEach(() => {
	process.env.TZ = "Asia/Seoul";
	vi.useFakeTimers({ now: table.nowMs });
});

afterEach(() => {
	if (zone === undefined) delete process.env.TZ;
	else process.env.TZ = zone;
	vi.useRealTimers();
	localStorage.clear();
	setLang("en");
});

/** Some engines put a narrow space before AM and PM; an alert shows a plain one. */
const plain = (text: string) => text.replace(/\s/gu, " ");

it.each(["en", "ko"] as const)("the alert of a limit says the desktop's words in %s", async (language) => {
	localStorage.setItem(
		"hebbian.settings.v1",
		JSON.stringify({ ...DEFAULT_SETTINGS_PREFERENCES, language }),
	);
	await ensureLangLoaded(language);
	setLang(language);
	expect(new Date().getTimezoneOffset()).toBe(-60 * table.offsetHours);
	const { copy, moments, alerts } = table.languages[language];
	expect(JSON.parse(plain(JSON.stringify(limitAlertCopy())))).toEqual(copy);
	for (const [atMs, shown] of moments) {
		expect(plain(momentLabelIn(language, atMs, table.nowMs))).toBe(shown);
	}
	expect(alerts.length).toBeGreaterThan(0);
	for (const { count, facts, body } of alerts) {
		const { account = "This account", window, scope, resets_at_ms: resetsAtMs, waiting } = facts;
		const said = limitNoticeMessage({
			count,
			account,
			window,
			...(scope ? { scope: { kind: "model", name: scope.name ?? "this model" } } : {}),
			...(resetsAtMs === undefined ? {} : { resetsAtMs }),
			...(waiting === undefined ? {} : { waiting }),
		});
		expect(plain(said.body)).toBe(body);
	}
});
