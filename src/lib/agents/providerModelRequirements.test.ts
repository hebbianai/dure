import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	chatRuntimeNoteText,
	exactRuntimeVersion,
	launchRuntimeVersion,
	modelRuntimeShortfall,
	modelRuntimeShortfallText,
} from "@/lib/agents/providerModelRequirements";

describe("provider model requirements", () => {
	it("accepts only exact x.y.z versions", () => {
		expect(exactRuntimeVersion("2.1.337")).toBe("2.1.337");
		expect(exactRuntimeVersion("10.0.0")).toBe("10.0.0");
		for (const value of ["2.1", "2.1.337-beta", "v2.1.337", " 2.1.337", 2, null]) {
			expect(exactRuntimeVersion(value)).toBeUndefined();
		}
	});

	it("compares each version part as a number", () => {
		const fable = { minimumRuntimeVersion: "2.1.290" };
		for (const older of ["2.1.234", "2.0.999", "1.99.999"]) {
			expect(modelRuntimeShortfall(fable, older)).toBeDefined();
		}
		for (const newer of ["2.1.290", "2.1.1000", "2.2.0", "10.0.0"]) {
			expect(modelRuntimeShortfall(fable, newer)).toBeUndefined();
		}
	});

	it("compares only a Chat launch with the backend's Chat runtime", () => {
		const catalog = { chatRuntimeVersion: "2.1.234" };
		expect(launchRuntimeVersion(catalog, "chat")).toBe("2.1.234");
		expect(launchRuntimeVersion(catalog, "terminal")).toBeUndefined();
		expect(launchRuntimeVersion({}, "chat")).toBeUndefined();
		expect(launchRuntimeVersion(undefined, "chat")).toBeUndefined();
	});

	it("names a shortfall only when both versions are known and the runtime is older", () => {
		const fable = { minimumRuntimeVersion: "2.1.290" };
		expect(modelRuntimeShortfall(fable, "2.1.234")).toBe("2.1.290");
		expect(modelRuntimeShortfall(fable, "2.1.290")).toBeUndefined();
		expect(modelRuntimeShortfall(fable, "2.1.337")).toBeUndefined();
		expect(modelRuntimeShortfall(fable, undefined)).toBeUndefined();
		expect(modelRuntimeShortfall({}, "2.1.234")).toBeUndefined();
	});

	it("names the program by the provider's label", () => {
		expect(modelRuntimeShortfallText("claude", "2.1.290")).toBe(
			t("agents.catalog.modelNeedsNewerRuntime", {
				program: "Claude Code",
				needed: "2.1.290",
			}),
		);
		expect(chatRuntimeNoteText("claude", "2.1.234")).toBe(
			t("agents.catalog.chatRuntimeVersion", {
				program: "Claude Code",
				running: "2.1.234",
			}),
		);
	});
});
