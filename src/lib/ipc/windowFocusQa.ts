import { invoke } from "@tauri-apps/api/core";

const WINDOW_FOCUS_QA_PLUGIN = "plugin:window-focus-qa";

export type WebviewStorageQaPeerRole = "native" | "js" | "recreated" | "isolated";

export interface QaWindowRequest {
	label: string;
	url?: string;
	fromConfig?: boolean;
	title?: string;
	width?: number;
	height?: number;
	minWidth?: number;
	minHeight?: number;
	x?: number;
	y?: number;
	visible?: boolean;
	focus?: boolean;
	focusable?: boolean;
	alwaysOnTop?: boolean;
	acceptFirstMouse?: boolean;
	inheritMainChrome?: boolean;
}

export function reportWindowFocusQa(report: unknown): Promise<void> {
	return invoke(`${WINDOW_FOCUS_QA_PLUGIN}|report_window`, { report });
}

export function windowFocusQaContext<T>(proof: string): Promise<T> {
	return invoke<T>(`${WINDOW_FOCUS_QA_PLUGIN}|window_context`, { proof });
}

export function webviewStorageQaSnapshot(
	proof: string,
): Promise<number[] | null> {
	return invoke(`${WINDOW_FOCUS_QA_PLUGIN}|storage_snapshot`, { proof });
}

export function openWebviewStorageQaPeer(
	proof: string,
	role: WebviewStorageQaPeerRole,
): Promise<void> {
	return invoke(`${WINDOW_FOCUS_QA_PLUGIN}|storage_peer`, { proof, role });
}

export function openQaWindow(request: QaWindowRequest): Promise<void> {
	return invoke(`${WINDOW_FOCUS_QA_PLUGIN}|open_qa_window`, { request });
}
