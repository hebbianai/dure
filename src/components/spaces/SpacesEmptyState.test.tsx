// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { currentLang, setLang } from "@/lib/i18n";
import * as onboardingEntry from "@/lib/onboarding/onboardingEntry";
import { SpacesEmptyState } from "@/components/spaces/SpacesEmptyState";

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

describe("SpacesEmptyState", () => {
	// 첫 사용자: 열 위치가 없으면 pane 추가 메뉴는 아무것도 못 연다. CTA가
	// 위치 추가로 변신해야 한다 (Emdash의 구성 적응형 CTA).
	it("위치가 없으면 폴더 추가가 유일한 다음 행동이다", () => {
		const onAddFolder = vi.fn();
		render(
			<SpacesEmptyState
				kind="no_locations"
				onAddFolder={onAddFolder}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: /폴더 추가하기/ }));
		expect(onAddFolder).toHaveBeenCalledOnce();
		expect(screen.queryByText(/\+ 버튼으로/)).toBeNull();
	});

	it("labels the secondary no-locations action as Start a new agent and opens the onboarding panel", () => {
		const previousLang = currentLang();
		setLang("en");
		const openSpy = vi
			.spyOn(onboardingEntry, "openOnboardingPanel")
			.mockImplementation(() => {});
		try {
			render(
				<SpacesEmptyState
					kind="no_locations"
					onAddFolder={vi.fn()}
					desktopId="space-1"
				/>,
			);
			const button = screen.getByRole("button", { name: "Start a new agent" });
			fireEvent.click(button);
			expect(openSpy).toHaveBeenCalledExactlyOnceWith("space-1");
		} finally {
			setLang(previousLang);
		}
	});

	it("위치가 있고 세션만 없으면 추가 메뉴를 가리킨다", () => {
		render(
			<SpacesEmptyState
				kind="no_sessions"
				onAddFolder={vi.fn()}
			/>,
		);
		expect(screen.getByText(/열린 세션이 없습니다/)).toBeTruthy();
		expect(screen.getByText(/\+ 버튼으로/)).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("leaves search clearing to the single search field", () => {
		render(<SpacesEmptyState kind="no_match" onAddFolder={vi.fn()} />);
		expect(screen.getByRole("status")).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
	});
});
