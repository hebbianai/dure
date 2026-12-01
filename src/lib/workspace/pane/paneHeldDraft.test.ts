import { afterEach, describe, expect, it, vi } from "vitest";
import {
	HELD_DRAFT_REVIEW_WINDOW_MS,
	publishPaneHeldDraft,
	readPaneHeldDraft,
	registerPaneHeldDraftResolver,
	requestHeldDraftReview,
	takeHeldDraftReview,
} from "./paneHeldDraft";

describe("pane held drafts", () => {
	afterEach(() => publishPaneHeldDraft("pane-a", undefined));

	it("keeps the text and the resolver of one pane, and forgets both together", () => {
		const resolve = vi.fn();
		publishPaneHeldDraft("pane-a", { revision: 3n, preview: "text" });
		const unregister = registerPaneHeldDraftResolver("pane-a", resolve);
		expect(readPaneHeldDraft("pane-a")).toEqual({
			draft: { revision: 3n, preview: "text" },
			resolve,
		});
		expect(readPaneHeldDraft("pane-b")).toEqual({});
		// An equal draft keeps the same snapshot, so subscribers do not churn.
		const before = readPaneHeldDraft("pane-a");
		publishPaneHeldDraft("pane-a", { revision: 3n, preview: "text" });
		expect(readPaneHeldDraft("pane-a")).toBe(before);

		unregister();
		expect(readPaneHeldDraft("pane-a")).toEqual({});
	});

	it("opens a row's request once, and never after its window", () => {
		requestHeldDraftReview("agent-1", 1_000);
		expect(takeHeldDraftReview("agent-1", 2_000)).toBe(true);
		expect(takeHeldDraftReview("agent-1", 2_000)).toBe(false);

		requestHeldDraftReview("agent-2", 1_000);
		expect(
			takeHeldDraftReview("agent-2", 1_000 + HELD_DRAFT_REVIEW_WINDOW_MS + 1),
		).toBe(false);
		expect(takeHeldDraftReview(undefined)).toBe(false);
	});
});
