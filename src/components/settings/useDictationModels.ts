// React wiring for Settings › Dictation speech model selection (#4965).
// Reads authoritative model state from the desktop adapter, listens for
// cross-window updates, and polls progress only while a download is active.
import { useCallback, useEffect, useRef, useState } from "react";
import { hasActiveModelDownload } from "@/lib/dictation/dictationModels";
import { nativeDictation } from "@/lib/dictation/dictationProvider";
import {
	type DictationModelsStateWire,
	dictationModelDownload,
	dictationModelDownloadCancel,
	dictationModelRemove,
	dictationModelSelect,
	dictationModels,
	onDictationModelsChanged,
} from "@/lib/ipc/dictation";

const DOWNLOAD_POLL_MS = 500;

export interface DictationModelsController {
	/** `null` outside Tauri or until the native adapter answers. */
	state: DictationModelsStateWire | null;
	pendingAction: boolean;
	actionError: string | null;
	selectModel(modelId: string): Promise<void>;
	downloadModel(modelId: string): Promise<void>;
	cancelDownload(): Promise<void>;
	removeModel(modelId: string): Promise<void>;
}

export function useDictationModels(enabled = true): DictationModelsController {
	const [state, setState] = useState<DictationModelsStateWire | null>(null);
	const [pendingAction, setPendingAction] = useState(false);
	const [actionError, setActionError] = useState<string | null>(null);
	const mounted = useRef(true);
	const requestSeq = useRef(0);
	const actionBusy = useRef(false);

	useEffect(() => {
		mounted.current = true;
		return () => {
			mounted.current = false;
		};
	}, []);

	const refresh = useCallback(async () => {
		if (!enabled || !nativeDictation.available()) return;
		const seq = ++requestSeq.current;
		try {
			const next = await dictationModels();
			if (mounted.current && seq === requestSeq.current && next && Array.isArray(next.models)) {
				setState(next);
			}
		} catch {
			// Outside Tauri or a stand-in bridge without dictation commands.
		}
	}, [enabled]);

	useEffect(() => {
		if (!enabled || !nativeDictation.available()) return;
		void refresh();
		return onDictationModelsChanged(() => {
			void refresh();
		});
	}, [enabled, refresh]);

	const downloading = hasActiveModelDownload(state);
	useEffect(() => {
		if (!enabled || !downloading || !nativeDictation.available()) return;
		const timer = setInterval(() => {
			void refresh();
		}, DOWNLOAD_POLL_MS);
		return () => clearInterval(timer);
	}, [enabled, downloading, refresh]);

	const selectModel = useCallback(
		async (modelId: string) => {
			if (actionBusy.current) return;
			actionBusy.current = true;
			setPendingAction(true);
			setActionError(null);
			const seq = ++requestSeq.current;
			try {
				const next = await dictationModelSelect(modelId);
				if (mounted.current && seq === requestSeq.current && next && Array.isArray(next.models)) {
					setState(next);
				}
			} catch (error) {
				if (mounted.current) {
					setActionError(typeof error === "string" ? error : "engine_failed");
				}
				await refresh();
			} finally {
				actionBusy.current = false;
				if (mounted.current) setPendingAction(false);
			}
		},
		[refresh],
	);

	const downloadModel = useCallback(
		async (modelId: string) => {
			if (actionBusy.current) return;
			actionBusy.current = true;
			setPendingAction(true);
			setActionError(null);
			try {
				await dictationModelDownload(modelId);
				await refresh();
			} catch (error) {
				if (mounted.current) {
					setActionError(typeof error === "string" ? error : "model_download_failed");
				}
				await refresh();
			} finally {
				actionBusy.current = false;
				if (mounted.current) setPendingAction(false);
			}
		},
		[refresh],
	);

	const cancelDownload = useCallback(async () => {
		if (actionBusy.current) return;
		actionBusy.current = true;
		setPendingAction(true);
		setActionError(null);
		try {
			await dictationModelDownloadCancel();
			await refresh();
		} catch (error) {
			if (mounted.current) {
				setActionError(typeof error === "string" ? error : "model_download_failed");
			}
			await refresh();
		} finally {
			actionBusy.current = false;
			if (mounted.current) setPendingAction(false);
		}
	}, [refresh]);

	const removeModel = useCallback(
		async (modelId: string) => {
			if (actionBusy.current) return;
			actionBusy.current = true;
			setPendingAction(true);
			setActionError(null);
			const seq = ++requestSeq.current;
			try {
				const next = await dictationModelRemove(modelId);
				if (mounted.current && seq === requestSeq.current && next && Array.isArray(next.models)) {
					setState(next);
				}
			} catch (error) {
				if (mounted.current) {
					setActionError(typeof error === "string" ? error : "model_remove_failed");
				}
				await refresh();
			} finally {
				actionBusy.current = false;
				if (mounted.current) setPendingAction(false);
			}
		},
		[refresh],
	);

	return {
		state,
		pendingAction,
		actionError,
		selectModel,
		downloadModel,
		cancelDownload,
		removeModel,
	};
}
