import { describe, expect, it } from "vitest";
import { pathFromHome } from "@/lib/ui/homePath";

describe("pathFromHome", () => {
	it("홈 아래 경로는 ~로 줄인다", () => {
		expect(pathFromHome("/Users/dev/repo", "/Users/dev")).toBe("~/repo");
		expect(pathFromHome("/Users/dev", "/Users/dev")).toBe("~");
	});

	it("홈을 모르거나 경계가 어긋나면 원본 그대로다", () => {
		expect(pathFromHome("/Users/dev/repo", null)).toBe("/Users/dev/repo");
		expect(pathFromHome("/Users/devx/repo", "/Users/dev")).toBe("/Users/devx/repo");
	});
});
