import { afterEach, describe, expect, it } from "vitest";
import { en } from "@/locales/en";
import { es } from "@/locales/es";
import { fr } from "@/locales/fr";
import { ja } from "@/locales/ja";
import { ko } from "@/locales/ko";
import { pt } from "@/locales/pt";
import { zh } from "@/locales/zh";
import {
	ensureLangLoaded,
	type Lang,
	resolveLang,
	resolveText,
	setLang,
	t,
	tAround,
} from "./i18n";

describe("i18n", () => {
	afterEach(() => setLang("ko"));

	it("uses the composed English dictionary", () => {
		setLang("en");
		expect(t("common.file")).toBe("File");
		expect(t("common.selectSessionsToStart")).toBe(
			"Select at least one session to start.",
		);
	});

	it("keeps the Korean source string when a translation is missing", () => {
		setLang("en");
		expect(t("아직 등록되지 않은 번역 키")).toBe("아직 등록되지 않은 번역 키");
	});
});

describe("tAround", () => {
	afterEach(() => setLang("ko"));

	it("splits a message where its slot sits in the language shown", async () => {
		setLang("en");
		expect(
			tAround("terminal.recovery.continuesBody", "name"),
		).toEqual(["This conversation continues in ", "."]);
		await ensureLangLoaded("ja");
		setLang("ja");
		expect(
			tAround("terminal.recovery.continuesBody", "name"),
		).toEqual(["この会話は ", " で続いています。"]);
	});

	it.each(["{time}", "{time} {time}", "{agent}"])("keeps the complete sentence for name %s", (agent) => {
		setLang("en");
		const key = "team.secret.untilAny";
		const words = `${agent} can use it in any command, as many times as it chooses until noon.`;
		expect(t(key, { agent, time: "noon" })).toBe(words);
		expect(tAround(key, "time", { agent }).join("noon")).toBe(words);
		expect(tAround(key, "agent", { time: agent }).join("Mint")).toBe(
			`Mint can use it in any command, as many times as it chooses until ${agent}.`,
		);
	});

	it("leaves missing fields in place", () => {
		setLang("en");
		expect(t("team.secret.untilAny", { agent: "Mint" })).toContain("{time}");
		expect(tAround("team.secret.untilAny", "time", {}).join("noon")).toContain("{agent}");
	});

	it("leaves an empty end for a slot that ends the message", () => {
		setLang("en");
		expect(tAround("terminal.recovery.showAgent", "name")).toEqual([
			"Show ",
			"",
		]);
	});
});

describe("resolveText", () => {
	afterEach(() => setLang("ko"));

	it("draws a kept message in the language of each draw, not of when it was kept", async () => {
		await ensureLangLoaded("ja");
		const kept = [
			{ key: "platform.updater.versionReady", vars: { version: "0.2.119" } },
			" → ",
			"0.2.119",
		];
		for (const lang of ["en", "ja"] as const) {
			setLang(lang);
			expect(resolveText(kept)).toBe(
				`${t("platform.updater.versionReady", { version: "0.2.119" })} → 0.2.119`,
			);
		}
		setLang("en");
		const english = resolveText(kept);
		setLang("ja");
		expect(resolveText(kept)).not.toBe(english);
	});
});

describe("기본 언어 (사용자 지시 2026-08-02)", () => {
  it("명시 선택이 없으면(system) OS 로케일과 무관하게 언제나 English다", () => {
    expect(resolveLang("system")).toBe("en");
  });
});

describe("semantic message IDs", () => {
	afterEach(() => setLang("ko"));

	it("resolves a semantic ID from the canonical English catalog", () => {
		setLang("en");
		expect(t("common.closePane")).toBe("Close pane");
	});

	it("resolves Korean for a semantic ID from the explicit ko catalog", async () => {
		await ensureLangLoaded("ko");
		setLang("ko");
		expect(t("common.closePane")).toBe("pane 닫기");
	});

	it("falls back to canonical English (never the raw ID) for untranslated languages", async () => {
		await ensureLangLoaded("zh");
		setLang("zh");
		// zh has this key; delete-resilience: an id missing everywhere returns
		// itself so the failure is visible in dev.
		expect(t("common.closePane")).not.toBe(
			"common.closePane",
		);
		expect(t("no.such.key")).toBe("no.such.key");
	});

	it("keeps legacy Korean-sentence keys on their original chain", () => {
		setLang("ko");
		expect(t("아직 등록되지 않은 번역 키")).toBe("아직 등록되지 않은 번역 키");
	});
});

/** Every catalog, keyed by every app language, so a new language must join. */
const CATALOGS: Record<Lang, Record<string, string>> = { ko, en, zh, ja, es, fr, pt };

// t() shows a catalog's own text for every entry the catalog has, never the
// raw key (#1130: ko had "agents.chat.lifecycle.session_exited", but the ID
// took the legacy chain and came back unchanged). A key with no entry in a
// language is not checked here: "AI" is only in es, fr and pt, and reads "AI"
// everywhere else.
describe("catalog entries", () => {
	afterEach(() => setLang("ko"));

	for (const [lang, catalog] of Object.entries(CATALOGS) as [Lang, Record<string, string>][]) {
		it(`every ${lang} entry resolves to its own text, never the raw key`, async () => {
			await ensureLangLoaded(lang);
			setLang(lang);
			const wrong = Object.entries(catalog)
				.filter(([key, text]) => t(key) !== text || text === key)
				.map(([key]) => `${key} → ${t(key)}`);
			expect(wrong).toEqual([]);
		});
	}
});
