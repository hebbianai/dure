// ipc/core — 백엔드 capability·호환성 프로브 + 시스템 하드웨어.
//
// ipc.ts 도메인 분할 1단계(2026-08-01): 내용은 구 src/lib/ipc.ts에서 그대로
// 옮겨졌고, 소비자는 barrel(src/lib/ipc.ts)을 통해 기존 경로를 유지한다.
// invoke 래퍼는 이 디렉토리에만 둔다(architecture fitness 게이트가 강제).
// transports가 raw 채널을 쓸 때 tauri api 직접 import 대신 이 재수출을
// 쓴다 — invoke-outside-ipc 경계 유지(IPC 표면은 ipc 모듈 소유).
export { Channel, convertFileSrc, isTauri } from "@tauri-apps/api/core";
export type TauriCoreModule = typeof import("@tauri-apps/api/core");
import { invoke } from "@tauri-apps/api/core";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import {
	type AppCompatibility,
	BACKEND_FEATURES,
	type BackendCapabilities,
	backendCapabilitiesSupport,
	classifyAppCompatibility,
} from "@/lib/platform/backendCompatibility";

export type { AppCompatibility, BackendCapabilities };
export { BACKEND_FEATURES };

export interface SystemHardwareProfile {
	logicalCores?: number;
	physicalMemoryBytes?: number;
}

export const systemHardwareProfile = () =>
	invoke<SystemHardwareProfile>("system_hardware_profile");

/** Storage selected by the running native app, shared by its additional windows. */
export const webviewStorageOptions = () =>
	invoke<{ dataStoreIdentifier?: number[]; dataDirectory?: string }>(
		"webview_storage_options",
	);

/** Opens a full workspace window on `desktopId`. The native app gives it the
 *  main window's options and its own label; only a full window may ask. */
export const openNativeDesktopWindow = (desktopId: string, title: string) =>
	invoke<void>("open_desktop_window", { desktopId, title });

export type NativeSecondaryWindowRole =
	| { kind: "popout"; desktopId: string }
	| { kind: "diff"; agentId: string }
	| {
			kind: "sessionWindow";
			agentId: string;
			sourceWindow?: string;
			sourcePane?: string;
	  }
	| { kind: "sourceControl" }
	| { kind: "presentation" };

export interface NativeSecondaryWindowFrame {
	width?: number;
	height?: number;
	x?: number;
	y?: number;
	center?: boolean;
	maximized?: boolean;
}

export interface NativeSecondaryWindowOptions {
	focus?: boolean;
	alwaysOnTop?: boolean;
	frame?: NativeSecondaryWindowFrame;
}

export interface NativeSecondaryWindowOpened {
	label: string;
	created: boolean;
}

/** Opens a secondary window (popout, diff, session, source control or
 *  presentation) by typed role. The native app chooses its label, URL, chrome
 *  and storage; only windows that hold panes may ask. */
export const openNativeSecondaryWindow = (
	role: NativeSecondaryWindowRole,
	title: string,
	options?: NativeSecondaryWindowOptions,
) =>
	invoke<NativeSecondaryWindowOpened>("open_secondary_window", {
		role,
		title,
		...(options ? { options } : {}),
	});

let backendCapabilitiesPromise: Promise<BackendCapabilities | null> | undefined;

export function backendCapabilities(
	refresh = false,
): Promise<BackendCapabilities | null> {
	if (refresh || !backendCapabilitiesPromise) {
		backendCapabilitiesPromise = invoke<BackendCapabilities>("app_caps").catch(
			() => null,
		);
	}
	return backendCapabilitiesPromise;
}

export async function appCompatibility(
	refresh = false,
): Promise<AppCompatibility> {
	return classifyAppCompatibility(
		frontendRuntimeObservation,
		await backendCapabilities(refresh),
	);
}

export async function backendSupports(feature: string): Promise<boolean> {
	const capabilities = await backendCapabilities();
	return backendCapabilitiesSupport(capabilities, feature);
}
