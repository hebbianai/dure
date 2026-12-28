// @vitest-environment jsdom
// 시안 2524:70567 — 720px 카드가 사라지고 스위치 행이 hairline으로만 나뉜다.
// 행 전체가 label이라 설명 문장을 눌러도 토글된다(시안이 행을 통째로 버튼으로
// 그린 의도). 스위치를 버튼 안에 넣으면 중첩 인터랙티브가 되므로 label로 감쌌다.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";

vi.mock("@/lib/ipc/notifications", () => ({
	notificationStatus: vi.fn(async () => ({
		authorization: "authorized",
		sender: "dure-app",
		presentation: "temporary",
	})),
	notificationRequestAuthorization: vi.fn(),
	notificationOpenSettings: vi.fn(async () => undefined),
	notificationBackendFailure: (error: unknown) => ({
		authorization: "unknown",
		sender: "unknown",
		detail: String(error),
	}),
}));
vi.mock("@/lib/settings/notify", () => ({ systemNotify: vi.fn() }));
const platform = vi.hoisted(() => ({ current: "macos" as "macos" | "windows" }));
const teamSpace = vi.hoisted(() => ({ shown: false }));
vi.mock("@/components/team/TeamSpaceRoot", () => ({
	useChannelsTabShown: () => teamSpace.shown,
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", () => ({
	isMacPlatform: () => platform.current === "macos",
	detectDesktopPlatform: () => platform.current,
}));

import { NotificationsPage } from "@/components/settings/NotificationsPage";
import { notificationOpenSettings } from "@/lib/ipc/notifications";
import { normalizedNotifyPrefs } from "@/lib/settings/notifyPrefs";
import { DEFAULT_NOTIFY_PREFS, useStore } from "@/store";

function eventSwitch(title: string, checked: boolean, description: string) {
	const row = within(screen.getByText(title).closest("label")!);
	expect(row.getByText(description)).toBeTruthy();
	return row.getByRole("switch", { checked });
}

afterEach(() => {
	cleanup();
	platform.current = "macos";
	teamSpace.shown = false;
	useStore.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS } });
});

describe("NotificationsPage", () => {
	it("toggles the switch when its description is clicked", () => {
		useStore.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS, enabled: true } });
		render(<NotificationsPage />);
		fireEvent.click(screen.getByText("백그라운드 이벤트에 대한 기본 시스템 알림입니다."));
		expect(useStore.getState().notifyPrefs.enabled).toBe(false);
	});

	it("shows three event switches and leaves older, incomplete preferences untouched on open", async () => {
		teamSpace.shown = true;
		const saved = normalizedNotifyPrefs({
			agentDone: true, approvalRequired: false, agentMessage: false, terminalBell: false, sound: "Ping",
		});
		useStore.setState({ notifyPrefs: saved });
		render(<NotificationsPage />);
		await screen.findByRole("button", { name: "지속적 알림 설정 열기" });
		expect(useStore.getState().notifyPrefs).toBe(saved);
		expect(screen.getAllByRole("switch").map(row => row.dataset.setting)).toEqual([
			"알림 활성화", "주의 필요", "메시지", "세션과 터미널", "집중하는 동안 억제", "Dock 배지",
		]);
		const needs = eventSwitch("주의 필요", false, "에이전트가 승인이나 답변을 기다리거나 에이전트 계정에 다시 로그인해야 합니다.");
		expect(eventSwitch("메시지", true, "팀원의 메시지와 멘션만 알립니다.")).toBeTruthy();
		const sessions = eventSwitch("세션과 터미널", true, "세션이나 터미널이 종료될 때만 알립니다.");
		fireEvent.click(needs);
		expect(useStore.getState().notifyPrefs).toEqual({ ...saved, approvalRequired: true });
		fireEvent.click(sessions);
		expect(useStore.getState().notifyPrefs).toEqual({ ...saved, approvalRequired: true, agentExited: false });
		fireEvent.click(sessions);
		expect(useStore.getState().notifyPrefs).toEqual({
			...saved, approvalRequired: true, agentExited: true, terminalBell: true,
		});
	});

	it("includes team messages by default only while the team space shows", () => {
		render(<NotificationsPage />);
		expect(screen.queryByText("다이렉트 메시지와 멘션")).toBeNull();
		expect(screen.queryByText(/팀원이/)).toBeNull();
		cleanup();
		teamSpace.shown = true;
		render(<NotificationsPage />);
		expect(useStore.getState().notifyPrefs.teamMessages).toBe(true);
		fireEvent.click(screen.getByText(/팀원이/));
		expect(useStore.getState().notifyPrefs).toMatchObject({ teamMessages: false, agentMessage: false, enabled: true });
		fireEvent.click(screen.getByText("메시지"));
		expect(useStore.getState().notifyPrefs).toMatchObject({ teamMessages: true, agentMessage: true, enabled: true });
	});

	it("changes the Dock badge independently of desktop notifications", () => {
		render(<NotificationsPage />);
		fireEvent.click(screen.getByText("Dock 배지"));
		expect(useStore.getState().notifyPrefs).toMatchObject({
			appIconBadge: false,
			enabled: true,
		});
	});

	it("hides the badge switch on platforms without a Dock", () => {
		platform.current = "windows";
		render(<NotificationsPage />);
		expect(screen.queryByText("Dock 배지")).toBeNull();
	});

	it("turns agent messages off and on without changing hidden team messages", () => {
		render(<NotificationsPage />);
		expect(useStore.getState().notifyPrefs.agentMessage).toBe(true);
		fireEvent.click(screen.getByText("메시지"));
		expect(useStore.getState().notifyPrefs).toMatchObject({ agentMessage: false, teamMessages: true });
		fireEvent.click(eventSwitch("메시지", false, "에이전트가 답변하거나 메시지를 보냅니다. 끄면 휴대폰에서도 에이전트의 메시지를 받지 않습니다."));
		expect(useStore.getState().notifyPrefs).toMatchObject({ agentMessage: true, teamMessages: true });
	});

	it("omits the old 720px card", () => {
		const { container } = render(<NotificationsPage />);
		expect(container.querySelector(".max-w-\\[720px\\]")).toBeNull();
	});

	it("links temporary macOS alerts to persistent notification settings", async () => {
		render(<NotificationsPage />);

		expect(
			await screen.findByText(
				"알림이 화면에 계속 남도록 macOS에서 알림 스타일을 ‘지속적’으로 설정하세요.",
			),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: "지속적 알림 설정 열기" }),
		);
		expect(notificationOpenSettings).toHaveBeenCalledOnce();
	});
});
