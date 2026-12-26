import { afterEach, describe, expect, it, vi } from "vitest";
import {
	closeUpdateCard,
	openUpdateCard,
	performUpdateNoticeAction,
	resetUpdateNotices,
	updateNoticeSnapshot,
	upsertUpdateNotice,
} from "@/lib/updates/updateNotice";

function notice(
	revision: string,
	run: () => void | Promise<void> = vi.fn(),
	sourceRef = "source.fixture",
) {
	return {
		sourceRef,
		revision,
		title: "Update available",
		description: `Revision ${revision}`,
		impact: "No session interruption",
		primaryAction: {
			label: "Update",
			progressLabel: "Updating…",
			completion: "resolve" as const,
			run,
		},
	};
}

describe("update notice projection", () => {
	afterEach(resetUpdateNotices);

	it("counts new versions without opening the card, before and after the person closes it (#4105)", () => {
		upsertUpdateNotice(notice("v1"));
		expect(updateNoticeSnapshot()).toMatchObject({ open: false, unresolvedCount: 1 });

		openUpdateCard();
		upsertUpdateNotice(notice("v2"));
		expect(updateNoticeSnapshot()).toMatchObject({
			open: true,
			notices: [{ revision: "v2", phase: "ready" }],
		});

		closeUpdateCard();
		upsertUpdateNotice(notice("v3"));
		expect(updateNoticeSnapshot()).toMatchObject({
			open: false,
			unresolvedCount: 1,
			notices: [{ revision: "v3" }],
		});
	});

	it("opens for an update the person starts and leaves the next one closed", async () => {
		upsertUpdateNotice(notice("v1"));
		const action = performUpdateNoticeAction("source.fixture");
		expect(updateNoticeSnapshot()).toMatchObject({
			open: true,
			notices: [{ phase: "running" }],
		});
		await action;
		expect(updateNoticeSnapshot()).toMatchObject({ open: false, unresolvedCount: 0 });

		upsertUpdateNotice(notice("v2"));
		expect(updateNoticeSnapshot().open).toBe(false);
	});

	it("shows a started update's failure first, even after the person closed the card", async () => {
		let fail!: (cause: Error) => void;
		const pending = new Promise<void>((_, reject) => {
			fail = reject;
		});
		upsertUpdateNotice({ ...notice("v1", vi.fn(), "dure.app"), importance: "application" });
		upsertUpdateNotice(notice("v1", () => pending));
		const action = performUpdateNoticeAction("source.fixture");
		closeUpdateCard();
		expect(updateNoticeSnapshot().open).toBe(false);

		fail(new Error("disk full"));
		await action;
		expect(updateNoticeSnapshot()).toMatchObject({
			open: true,
			notices: [
				{ sourceRef: "source.fixture", phase: "failed", error: "disk full" },
				{ sourceRef: "dure.app" },
			],
		});
	});

	it("has no card to open without an update", () => {
		openUpdateCard();
		expect(updateNoticeSnapshot().open).toBe(false);
	});

	it("does not let an older action completion resolve a replacement revision", async () => {
		let finish!: () => void;
		const pending = new Promise<void>((resolve) => {
			finish = resolve;
		});
		upsertUpdateNotice(notice("v1", () => pending));
		const action = performUpdateNoticeAction("source.fixture");
		upsertUpdateNotice(notice("v2"));

		finish();
		await action;

		expect(updateNoticeSnapshot()).toMatchObject({
			unresolvedCount: 1,
			notices: [{ revision: "v2" }],
		});
	});
});
