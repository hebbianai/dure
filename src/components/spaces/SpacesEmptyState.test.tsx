// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { SpacesEmptyState } from "@/components/spaces/SpacesEmptyState";

afterEach(() => {
	cleanup();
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

	it("offers only the folder picker without projects", () => {
		render(<SpacesEmptyState kind="no_locations" onAddFolder={vi.fn()} />);
		expect(screen.getAllByRole("button")).toHaveLength(1);
		expect(screen.queryByRole("button", { name: t("common.openGettingStarted") })).toBeNull();
	});

	it("shows the empty session state without suggesting an agent start", () => {
		render(
			<SpacesEmptyState
				kind="no_sessions"
				onAddFolder={vi.fn()}
			/>,
		);
		expect(screen.getByText(/열린 세션이 없습니다/)).toBeTruthy();
		expect(screen.queryByText(/\+ 버튼으로/)).toBeNull();
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("leaves search clearing to the single search field", () => {
		render(<SpacesEmptyState kind="no_match" onAddFolder={vi.fn()} />);
		expect(screen.getByRole("status")).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
	});
});
