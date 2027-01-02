// @vitest-environment jsdom
// 시안 2525:72518 — 720px 카드와 목록을 담던 sunken 카드를 걷어내고, 행 사이
// 구분선 없이 24px 간격만으로 나눈다. 상자로 남는 건 안내 배너 하나뿐이다.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { currentLang, ensureLangLoaded, setLang, type Lang } from "@/lib/i18n";

const macosPermissions = vi.fn();
const openPrivacyPane = vi.fn(async (_pane: string) => {});
const requestPrivacyPrompt = vi.fn(async (_kind: string) => {});
const requestMacosLocalNetwork = vi.fn<
	() => Promise<{
		underStarter: boolean;
		sent: boolean;
		starterBuild?: string | null;
	}>
>(async () => ({
	underStarter: false,
	sent: false,
	starterBuild: null,
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	macosPermissions: () => macosPermissions(),
	openPrivacyPane: (pane: string) => openPrivacyPane(pane),
	requestPrivacyPrompt: (kind: string) => requestPrivacyPrompt(kind),
}));

vi.mock("@/lib/ipc/macosLocalNetwork", () => ({
	requestMacosLocalNetwork: () => requestMacosLocalNetwork(),
}));

import { MacosPermsPage } from "@/components/settings/MacosPermsPage";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const PERMS = {
	microphone: false,
	camera: null,
	screen_recording: true,
	accessibility: true,
	full_disk: true,
	bluetooth: true,
};

afterEach(() => {
	vi.useRealTimers();
	cleanup();
	macosPermissions.mockReset();
	openPrivacyPane.mockClear();
	requestPrivacyPrompt.mockClear();
	requestMacosLocalNetwork.mockReset();
	requestMacosLocalNetwork.mockResolvedValue({ underStarter: false, sent: false });
	useStore.setState({ uiPrefs: { ...DEFAULT_UI_PREFS } });
});

describe("MacosPermsPage", () => {
	it("권한 아홉 줄을 모두 그린다", async () => {
		macosPermissions.mockResolvedValue(PERMS);
		render(<MacosPermsPage />);
		await waitFor(() => expect(screen.getByText("마이크")).toBeTruthy());
		for (const label of [
			"마이크",
			"카메라",
			"화면 녹화",
			"접근성",
			"전체 디스크 액세스",
			"자동화",
			"로컬 네트워크",
			"USB 장치",
			"블루투스",
		]) {
			expect(screen.getByText(label)).toBeTruthy();
		}
	});

	// 시안은 행마다 버튼 하나만 그렸지만, 프롬프트가 이미 거부된 뒤에는 아무 일도
	// 일어나지 않아 "설정 열기"가 유일한 탈출구가 된다.
	it("자동화·로컬 네트워크는 권한 요청과 설정 열기를 함께 준다", async () => {
		macosPermissions.mockResolvedValue(PERMS);
		render(<MacosPermsPage />);
		await waitFor(() => expect(screen.getByText("자동화")).toBeTruthy());
		expect(screen.getAllByRole("button", { name: /권한 요청/ })).toHaveLength(2);
		expect(screen.getAllByRole("button", { name: /설정 열기/ })).toHaveLength(9);
	});

	it("프로브가 실패해도 목록은 그대로 그린다", async () => {
		macosPermissions.mockRejectedValue(new Error("no ipc"));
		render(<MacosPermsPage />);
		await waitFor(() => expect(screen.getByText("마이크")).toBeTruthy());
		// 상태를 모르면 전부 "수동 확인"으로 떨어진다.
		expect(screen.getAllByText("수동 확인").length).toBe(9);
	});

	// TCC 프롬프트가 이름 대는 경로와 대조할 수 있도록 권한이 붙는 실제 번들을 보인다.
	it("권한이 속한 앱 번들 경로와 버전을 보인다", async () => {
		macosPermissions.mockResolvedValue({
			...PERMS,
			app_bundle_path: "/Applications/Dure.app",
			app_version: "0.2.49",
		});
		const { container } = render(<MacosPermsPage />);
		const identity = await screen.findByText((text) =>
			text.includes("/Applications/Dure.app (Dure 0.2.49)"),
		);
		expect(identity.textContent).toContain("dure diagnostics");
		expect(identity.hasAttribute("data-selectable")).toBe(true);
		expect(container.querySelectorAll("[data-selectable]")).toHaveLength(1);
	});

	it("번들 경로를 모르는 이전 백엔드에서는 신원 줄을 그리지 않는다", async () => {
		macosPermissions.mockResolvedValue(PERMS);
		const { container } = render(<MacosPermsPage />);
		await waitFor(() => expect(screen.getByText("마이크")).toBeTruthy());
		expect(container.querySelectorAll("[data-selectable]")).toHaveLength(0);
	});

	it("새로고침을 누르면 권한을 다시 조회한다", async () => {
		macosPermissions.mockResolvedValue(PERMS);
		render(<MacosPermsPage />);
		await waitFor(() => expect(macosPermissions).toHaveBeenCalledTimes(1));
		fireEvent.click(screen.getByRole("button", { name: /새로고침/ }));
		await waitFor(() => expect(macosPermissions).toHaveBeenCalledTimes(2));
	});

	it.each([
		["en", "Accessibility", "Device Control and Data Access", "System & App Protection Override"],
		["zh", "辅助功能", "设备控制和数据访问", "系统与 App 保护覆盖"],
		["ko", "접근성", "기기 제어 및 데이터 접근", "시스템 및 앱 보호 기능 오버라이드"],
		["ja", "アクセシビリティ", "デバイスの制御とデータへのアクセス", "システムとアプリの保護を無視"],
		["es", "Accesibilidad", "Control de dispositivos y acceso a datos", "Anulación de las protecciones del sistema y las apps"],
		["fr", "Accessibilité", "Contrôle de l’appareil et accès aux données", "Ignorer les protections du système et des apps"],
		["pt", "Acessibilidade", "Controle do Dispositivo e Acesso a Dados", "Ignorar Proteção do Sistema e dos Apps"],
	] as [Lang, string, string, string][])(
		"names the row for macOS 26, 27.0 and 27.3 in %s",
		async (lang, v26, v27, v273) => {
			const previous = currentLang();
			await ensureLangLoaded(lang);
			setLang(lang);
			try {
				for (const [version, expected] of [
					["26.5.0", v26],
					["27.0.1", v27],
					["27.3.0", v273],
				] as const) {
					macosPermissions.mockResolvedValue({
						...PERMS,
						app_bundle_path: `/Applications/Dure-${version}.app`,
						app_version: "0.3.96",
						macos_version: version,
					});
					render(<MacosPermsPage />);
					await screen.findByText((text) =>
						text.includes(`/Applications/Dure-${version}.app`),
					);
					expect(screen.getByText(expected)).toBeTruthy();
					cleanup();
				}
			} finally {
				setLang(previous);
			}
		},
	);

	it("shows scope disclosure and Recently Requested guidance before allowing on macOS 27.3", async () => {
		const previous = currentLang();
		setLang("en");
		try {
			macosPermissions.mockResolvedValue({
				...PERMS,
				accessibility: false,
				macos_version: "27.3.0",
			});
			render(<MacosPermsPage />);
			await waitFor(() => expect(screen.getByText("System & App Protection Override")).toBeTruthy());
			expect(screen.getByText(/opens the whole Mac, including messages, mail, and photos/)).toBeTruthy();
			expect(screen.getByText(/Choosing single apps is enough/)).toBeTruthy();
			expect(screen.getByText(/press \+, then choose Dure under Recently Requested/)).toBeTruthy();
		} finally {
			setLang(previous);
		}
	});

	it.each([
		["26.5.0", "Accessibility"],
		["27.0.1", "Device Control and Data Access"],
	] as const)(
		"shows whole-Mac scope disclosure without 27.3 hints before allowing on macOS %s",
		async (version, label) => {
			const previous = currentLang();
			setLang("en");
			try {
				macosPermissions.mockResolvedValue({
					...PERMS,
					accessibility: false,
					app_bundle_path: "/Applications/Dure.app",
					app_version: "0.3.96",
					macos_version: version,
				});
				render(<MacosPermsPage />);
				await screen.findByText((text) => text.includes("/Applications/Dure.app"));
				expect(screen.getByText(label)).toBeTruthy();
				expect(screen.getByText(/opens the whole Mac, including messages, mail, and photos/)).toBeTruthy();
				expect(screen.queryByText(/Choosing single apps/)).toBeNull();
				expect(screen.queryByText(/Recently Requested/)).toBeNull();
			} finally {
				setLang(previous);
			}
		},
	);

	it("shows Allowed for some or all apps and hides pre-allow hints when trusted on macOS 27.3", async () => {
		const previous = currentLang();
		setLang("en");
		try {
			macosPermissions.mockResolvedValue({
				...PERMS,
				accessibility: true,
				macos_version: "27.3.0",
			});
			render(<MacosPermsPage />);
			await waitFor(() => expect(screen.getByText("Allowed for some or all apps")).toBeTruthy());
			expect(screen.queryByText(/messages, mail, and photos/)).toBeNull();
			expect(screen.queryByText(/Recently Requested/)).toBeNull();
		} finally {
			setLang(previous);
		}
	});

	it("omits pre-allow hints when the probe fails or accessibility status is unknown", async () => {
		const previous = currentLang();
		setLang("en");
		try {
			macosPermissions.mockResolvedValue({
				...PERMS,
				accessibility: null,
				macos_version: "27.3.0",
			});
			render(<MacosPermsPage />);
			await waitFor(() => expect(screen.getByText("System & App Protection Override")).toBeTruthy());
			expect(screen.queryByText(/messages, mail, and photos/)).toBeNull();
			expect(screen.queryByText(/Recently Requested/)).toBeNull();
		} finally {
			setLang(previous);
		}
	});

	it("wraps the app-identity line between words, breaks the path only after /, and keeps dure diagnostics whole in code", async () => {
		const previous = currentLang();
		setLang("en");
		try {
			macosPermissions.mockResolvedValue({
				...PERMS,
				app_bundle_path: "/Applications/Dure.app",
				app_version: "0.3.96",
			});
			render(<MacosPermsPage />);
			const identity = await screen.findByText((text) =>
				text.includes("/Applications/Dure.app (Dure 0.3.96)"),
			);
			expect(identity.className).not.toContain("break-all");
			expect(identity.querySelectorAll("wbr")).toHaveLength(1);
			const code = identity.querySelector("code");
			expect(code?.textContent).toBe("dure diagnostics");
			expect(code?.className).toContain("whitespace-nowrap");
		} finally {
			setLang(previous);
		}
	});

	it("shows the Don't Allow note naming System Settings Local Network and each Dure entry (#4060)", async () => {
		const previous = currentLang();
		setLang("en");
		try {
			macosPermissions.mockResolvedValue(PERMS);
			render(<MacosPermsPage />);
			const note = await screen.findByText(/turn on each Dure entry under System Settings → Privacy & Security → Local Network/);
			expect(note).toBeTruthy();
		} finally {
			setLang(previous);
		}
	});

	it("routes Local network Request access through the backend 3 s probe loop with Checking… label, and falls back to the app otherwise (#4060)", async () => {
		const BUILD_UUID = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
		const previous = currentLang();
		setLang("en");
		vi.useFakeTimers();
		try {
			macosPermissions.mockResolvedValue(PERMS);
			requestMacosLocalNetwork
				.mockResolvedValueOnce({ underStarter: true, sent: true, starterBuild: BUILD_UUID })
				.mockResolvedValueOnce({ underStarter: true, sent: true, starterBuild: BUILD_UUID })
				.mockResolvedValueOnce({ underStarter: false, sent: false });
			render(<MacosPermsPage />);
			await act(async () => {
				await Promise.resolve();
			});
			const buttons = screen.getAllByRole("button", { name: "Request access" });
			// Second Request access button belongs to Local network (first is Automation).
			fireEvent.click(buttons[1]);
			await act(async () => {
				await Promise.resolve();
			});
			expect(requestMacosLocalNetwork).toHaveBeenCalledTimes(1);
			const checkingButton = screen.getByRole("button", {
				name: "Checking…",
			}) as HTMLButtonElement;
			expect(checkingButton.disabled).toBe(true);

			await act(async () => {
				await vi.advanceTimersByTimeAsync(3_000);
			});
			expect(requestMacosLocalNetwork).toHaveBeenCalledTimes(2);
			expect(requestPrivacyPrompt).not.toHaveBeenCalled();
			expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
			expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
				BUILD_UUID,
			);

			const refreshedButtons = screen.getAllByRole("button", {
				name: "Request access",
			});
			fireEvent.click(refreshedButtons[1]);
			await act(async () => {
				await Promise.resolve();
			});
			expect(requestPrivacyPrompt).toHaveBeenCalledWith("local_network");
		} finally {
			vi.useRealTimers();
			setLang(previous);
		}
	});

	it("ignores rapid double-clicks on Local network Request access and aborts polling on unmount (#4060)", async () => {
		const BUILD_UUID = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
		const previous = currentLang();
		setLang("en");
		vi.useFakeTimers();
		try {
			macosPermissions.mockResolvedValue(PERMS);
			requestMacosLocalNetwork.mockResolvedValue({
				underStarter: true,
				sent: false,
				starterBuild: BUILD_UUID,
			});
			const { unmount } = render(<MacosPermsPage />);
			await act(async () => {
				await Promise.resolve();
			});
			const buttons = screen.getAllByRole("button", { name: "Request access" });
			fireEvent.click(buttons[1]);
			fireEvent.click(buttons[1]);
			await act(async () => {
				await Promise.resolve();
			});
			expect(requestMacosLocalNetwork).toHaveBeenCalledTimes(1);

			unmount();
			await act(async () => {
				await vi.advanceTimersByTimeAsync(30_000);
			});
			expect(requestMacosLocalNetwork).toHaveBeenCalledTimes(1);
			expect(requestPrivacyPrompt).not.toHaveBeenCalled();
		} finally {
			vi.useRealTimers();
			setLang(previous);
		}
	});
});
