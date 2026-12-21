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
		expect(formatWorkedDuration(45_000)).toBe("45s");
		expect(formatWorkedDuration(125_000)).toBe("2m 05s");
		expect(formatWorkedDuration(3_720_000)).toBe("1h 02m");
	});

	it("says them in the reader's language", () => {
		setLang("ko");
		expect(formatWorkedDuration(45_000)).toBe("45초");
		expect(formatWorkedDuration(125_000)).toBe("2분 05초");
		expect(formatWorkedDuration(3_720_000)).toBe("1시간 02분");
	});
});
