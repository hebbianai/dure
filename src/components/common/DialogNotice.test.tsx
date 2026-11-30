// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { DialogNotice } from "@/components/common/DialogNotice";

afterEach(cleanup);

describe("DialogNotice", () => {
	it("renders a muted bordered notice and merges caller classes", () => {
		render(
			<DialogNotice className="mt-1">
				워크트리는 삭제하지 않습니다.
			</DialogNotice>,
		);
		const notice = screen.getByText("워크트리는 삭제하지 않습니다.");
		expect(notice.tagName).toBe("P");
		expect(notice.className).toContain("bg-muted/30");
		expect(notice.className).toContain("border-border/60");
		expect(notice.className).toContain("mt-1");
	});
});
