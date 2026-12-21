import { afterEach, describe, expect, it } from "vitest";
import {
	formatWorkedDuration,
	opaqueJsonText,
} from "@/lib/agents/chat/chatFormat";
import { currentLang, setLang, t } from "@/lib/i18n";

describe("opaqueJsonText", () => {
	it("pretty-prints serializable payloads", () => {
		expect(opaqueJsonText({ a: 1 })).toBe('{\n  "a": 1\n}');
	});

	it("degrades to the opaque notice for unserializable payloads", () => {
		const cyclic: Record<string, unknown> = {};
		cyclic.self = cyclic;
		expect(opaqueJsonText(cyclic)).toBe(t("agents.chat.opaqueValue"));
	});
});

describe("formatWorkedDuration", () => {
	const shown = currentLang();
	afterEach(() => setLang(shown));

	it("formats seconds, minutes, and hours", () => {
		setLang("en");
		expect(formatWorkedDuration(45_000)).toBe("45 sec");
		expect(formatWorkedDuration(125_000)).toBe("2 min 5 sec");
		expect(formatWorkedDuration(3_720_000)).toBe("1 hr 2 min");
		// A part that is zero is left out.
		expect(formatWorkedDuration(120_000)).toBe("2 min");
		expect(formatWorkedDuration(3_600_000)).toBe("1 hr");
	});

	it("says them in the reader's language", () => {
		setLang("ko");
		expect(formatWorkedDuration(45_000)).toBe("45초");
		expect(formatWorkedDuration(125_000)).toBe("2분 5초");
		expect(formatWorkedDuration(3_720_000)).toBe("1시간 2분");
	});
});
