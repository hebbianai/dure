// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { useBackendLoopDismissalStore } from "@/lib/work/backendLoopNotice";

const mocks = vi.hoisted(() => ({
	feedbackEnvironment: vi.fn(),
	submitFeedback: vi.fn(),
	writeText: vi.fn(),
	save: vi.fn(),
	saveErrorReportBundle: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: mocks.writeText,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	save: mocks.save,
}));
vi.mock("@/lib/ipc", () => ({
	saveErrorReportBundle: mocks.saveErrorReportBundle,
}));
vi.mock("@/lib/ipc/feedback", async () => {
	const actual =
		await vi.importActual<typeof import("@/lib/ipc/feedback")>(
			"@/lib/ipc/feedback",
		);
	return {
		...actual,
		feedbackEnvironment: mocks.feedbackEnvironment,
		submitFeedback: mocks.submitFeedback,
	};
});

import { WorkBackendLoopBanner } from "@/components/work/WorkBackendLoopBanner";

function localStatus(
	failingLoops?: BackendStatus["failingLoops"],
): BackendStatus {
	return {
		profileId: "local",
		remote: null,
		kind: "current",
		version: "0.3.171",
		...(failingLoops && failingLoops.length > 0 ? { failingLoops } : {}),
	};
}

beforeEach(() => {
	vi.clearAllMocks();
	setLang("en");
	useBackendLoopDismissalStore.getState().reset();
	mocks.feedbackEnvironment.mockResolvedValue({
		os: "macOS 15.0",
		arch: "arm64",
	});
	useBackendCompatibilityStore.setState({
		compatibility: {
			mode: "current",
			comparisonBasis: "runtime-fingerprint",
			frontendBuildId: "0.3.171",
			frontendSourceRevision: null,
			frontendWorktreeOverlay: "clean",
			frontendRuntimeFingerprint: null,
			backend: {
				buildId: "0.3.171",
				packageVersion: "0.3.171",
				runtimeFingerprint: null,
			},
			missingFeatures: [],
		} as never,
		localBackend: localStatus(),
		backends: [],
		profiles: [],
	});
});

afterEach(() => {
	cleanup();
	useBackendLoopDismissalStore.getState().reset();
	useBackendCompatibilityStore.setState({
		compatibility: null,
		localBackend: null,
		backends: [],
		profiles: [],
	});
});

describe("WorkBackendLoopBanner", () => {
	it("shows nothing while all background loops are healthy", () => {
		const { container } = render(<WorkBackendLoopBanner />);
		expect(container.textContent).toBe("");
	});

	it("shows one plain-language notice, previews the sanitized report before sending, and clears on recovery", async () => {
		useBackendCompatibilityStore.setState({
			localBackend: localStatus([
				{
					loop: "pull_requests",
					place: "control-plane/src/pull_requests.rs:42",
					sinceMs: 1_700_000_000_000,
				},
			]),
		});

		render(<WorkBackendLoopBanner />);

		const banner = screen.getByRole("status");
		expect(banner.textContent).toContain(
			"Dure can't watch your pull requests right now.",
		);
		expect(banner.textContent).not.toContain("pull_requests");

		// Clicking Report error opens the existing preview dialog without sending anything.
		fireEvent.click(screen.getByRole("button", { name: "Report error" }));

		const preview = await screen.findByLabelText("Error report JSON preview");
		const notes = screen.getByLabelText(
			"Steps to reproduce and expected behavior",
		) as HTMLTextAreaElement;
		expect(notes.placeholder).toBe(
			"Anything you noticed before this message (optional).",
		);
		const json = preview.textContent ?? "";
		expect(json).toContain('"boundary": "backend-loop"');
		expect(json).toContain('"code": "pull_requests"');
		expect(json).toContain(
			'"reference": "control-plane/src/pull_requests.rs:42"',
		);
		expect(json).toContain('"code": "0.3.171"');
		expect(mocks.submitFeedback).not.toHaveBeenCalled();

		// Recovery while the dialog is open hides the banner but keeps the open dialog intact.
		act(() => {
			useBackendCompatibilityStore.setState({
				localBackend: localStatus([]),
			});
		});
		expect(screen.queryByRole("status")).toBeNull();
		expect(screen.getByLabelText("Error report JSON preview")).toBeTruthy();

		// Closing the dialog leaves nothing behind.
		fireEvent.click(screen.getByText("Close"));
		await waitFor(() =>
			expect(screen.queryByLabelText("Error report JSON preview")).toBeNull(),
		);
	});

	it("keeps personal server names out of the error report even when naming the server in the banner", async () => {
		useBackendCompatibilityStore.setState({
			localBackend: localStatus([]),
			backends: [
				{
					profileId: "secret-box",
					remote: { host: "secret.internal", port: 22, user: "alice" },
					kind: "current",
					version: "0.3.170",
					failingLoops: [
						{
							loop: "schedules",
							place: "control-plane/src/schedule_runtime.rs:88",
							sinceMs: 1_700_000_000_000,
						},
					],
				},
			],
		});

		render(<WorkBackendLoopBanner />);

		expect(screen.getByRole("status").textContent).toContain(
			"secret-box — Dure can't run scheduled agents right now.",
		);
		fireEvent.click(screen.getByRole("button", { name: "Report error" }));

		const preview = await screen.findByLabelText("Error report JSON preview");
		const json = preview.textContent ?? "";
		expect(json).toContain("schedules");
		expect(json).toContain("control-plane/src/schedule_runtime.rs:88");
		expect(json).toContain("0.3.170");
		expect(json).not.toContain("secret-box");
		expect(json).not.toContain("secret.internal");
		expect(json).not.toContain("alice");
	});

	it("keeps dismissal across unmount/remount and transient unreachability, then reappears on a fresh episode after recovery", () => {
		useBackendCompatibilityStore.setState({
			localBackend: localStatus([
				{
					loop: "pull_requests",
					place: "control-plane/src/pull_requests.rs:42",
					sinceMs: 100,
				},
			]),
		});

		const firstRender = render(<WorkBackendLoopBanner />);
		expect(screen.getByRole("status")).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "Close" }));
		expect(screen.queryByRole("status")).toBeNull();

		// Switching away from Work and returning must not re-show the dismissed episode.
		firstRender.unmount();
		render(<WorkBackendLoopBanner />);
		expect(screen.queryByRole("status")).toBeNull();

		// Transient unreachability must not clear dismissal either.
		act(() => {
			useBackendCompatibilityStore.setState({
				localBackend: {
					profileId: "local",
					remote: null,
					kind: "unreachable",
				},
			});
		});
		act(() => {
			useBackendCompatibilityStore.setState({
				localBackend: localStatus([
					{
						loop: "pull_requests",
						place: "control-plane/src/pull_requests.rs:42",
						sinceMs: 100,
					},
				]),
			});
		});
		expect(screen.queryByRole("status")).toBeNull();

		// Recovery clears dismissal, so a fresh episode shows again.
		act(() => {
			useBackendCompatibilityStore.setState({
				localBackend: localStatus([]),
			});
		});
		act(() => {
			useBackendCompatibilityStore.setState({
				localBackend: localStatus([
					{
						loop: "pull_requests",
						place: "control-plane/src/pull_requests.rs:42",
						sinceMs: 200,
					},
				]),
			});
		});
		expect(screen.getByRole("status").textContent).toContain(
			"Dure can't watch your pull requests right now.",
		);
	});

	it("renders Korean notice and background-loop note placeholder when lang is ko", async () => {
		setLang("ko");
		useBackendCompatibilityStore.setState({
			localBackend: localStatus([
				{
					loop: "pull_requests",
					place: "control-plane/src/pull_requests.rs:42",
					sinceMs: 1_700_000_000_000,
				},
			]),
		});

		render(<WorkBackendLoopBanner />);

		expect(screen.getByRole("status").textContent).toContain(
			"지금은 Dure가 풀 리퀘스트를 지켜볼 수 없습니다.",
		);
		fireEvent.click(screen.getByRole("button", { name: "오류 보고" }));

		await screen.findByLabelText("오류 보고서 JSON 미리보기");
		const notes = screen.getByLabelText(
			"재현 방법과 기대한 동작",
		) as HTMLTextAreaElement;
		expect(notes.placeholder).toBe(
			"이 안내가 나오기 전에 눈에 띈 점이 있으면 적으세요(선택).",
		);
	});
});
