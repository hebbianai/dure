import { useCallback, useEffect, useRef, useState } from "react";
import { NumberField } from "@/components/settings/NumberField";
import { SettingRow } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { t } from "@/lib/i18n";
import {
	type QueuedStartLimitSnapshot,
	readWorkingAgentsLimit,
	setWorkingAgentsLimit,
} from "@/lib/ipc/dureAgentStartQueue";
import { dureBackendAuthorityChanged } from "@/lib/ipc/dureBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	normalizeWorkingAgentsLimit,
	WORKING_AGENTS_MAX_LIMIT,
	WORKING_AGENTS_MIN_LIMIT,
} from "@/lib/work/workStartQueue";
import { refreshWorkStartQueue } from "@/lib/work/workStartQueueRuntime";

export interface WorkingAgentsLimitSettingProps {
	readonly read?: () => Promise<QueuedStartLimitSnapshot | undefined>;
	readonly configure?: (
		maxWorking: number | null,
		snapshot: QueuedStartLimitSnapshot,
	) => Promise<QueuedStartLimitSnapshot>;
}

const defaultRead = () => readWorkingAgentsLimit(LOCAL_BACKEND_PROFILE);
const defaultConfigure = (
	maxWorking: number | null,
	snapshot: QueuedStartLimitSnapshot,
) =>
	setWorkingAgentsLimit(
		LOCAL_BACKEND_PROFILE,
		maxWorking,
		snapshot.routeAuthority,
	);

/** Concurrent working-agents limit in Settings › Agents › New agents (#4858).
 * Reads and updates the local backend's `agent_spawn.queue.v1` limit; hidden
 * when the local backend predates `agent_spawn.queue.v1` or is not mounted. */
export function WorkingAgentsLimitSetting({
	read = defaultRead,
	configure = defaultConfigure,
}: WorkingAgentsLimitSettingProps) {
	const [snapshot, setSnapshot] = useState<QueuedStartLimitSnapshot | null>(
		null,
	);
	const [saving, setSaving] = useState(false);
	const [failedLimit, setFailedLimit] = useState<number | null | undefined>(
		undefined,
	);
	const [fieldKey, setFieldKey] = useState(0);
	const mountedRef = useRef(true);
	const skipBlurCommitRef = useRef(false);

	useEffect(() => {
		mountedRef.current = true;
		void read()
			.then((next) => {
				if (mountedRef.current && next) setSnapshot(next);
			})
			.catch(() => {
				// Leave the control hidden when the local backend is unavailable.
			});
		return () => {
			mountedRef.current = false;
		};
	}, [read]);

	const applyLimit = useCallback(
		async (maxWorking: number | null, refreshFirst = false) => {
			if (!snapshot || saving) return;
			setSaving(true);
			setFailedLimit(undefined);
			let target = snapshot;
			try {
				if (refreshFirst) {
					const latest = await Promise.resolve()
						.then(() => read())
						.catch(() => undefined);
					if (!mountedRef.current) return;
					if (latest) {
						target = latest;
						setSnapshot(latest);
					}
				}
				let updated: QueuedStartLimitSnapshot;
				try {
					updated = await configure(maxWorking, target);
				} catch (error) {
					if (!dureBackendAuthorityChanged(error)) throw error;
					const latest = await read();
					if (!mountedRef.current) return;
					if (!latest) throw error;
					target = latest;
					setSnapshot(latest);
					updated = await configure(maxWorking, latest);
				}
				if (!mountedRef.current) return;
				setSnapshot(updated);
				refreshWorkStartQueue(LOCAL_BACKEND_PROFILE);
			} catch {
				if (!mountedRef.current) return;
				setFailedLimit(maxWorking);
				setFieldKey((value) => value + 1);
			} finally {
				if (mountedRef.current) setSaving(false);
			}
		},
		[configure, read, saving, snapshot],
	);

	if (!snapshot) return null;

	const { room } = snapshot;
	const title = t("settings.agents.workingLimit.title");
	const mode: "auto" | "limit" =
		room.configuredMaxWorking === null ? "auto" : "limit";
	const limitValue = room.configuredMaxWorking ?? room.autoMaxWorking;

	return (
		<div
			className="flex flex-col gap-1.5"
			data-part="workingAgents"
			data-setting={title}
		>
			<SettingRow
				shownTitle={<span data-part="workingAgents">{title}</span>}
				title={title}
				desc={t("settings.agents.workingLimit.desc")}
				align="center"
			>
				<div className="flex items-center gap-2">
					<div
						onMouseDownCapture={(event) => {
							// Clicking Auto while editing the number field blurs the field
							// first; skip committing that abandoned draft so Auto wins.
							const target = event.target as HTMLElement | null;
							const radio = target?.closest('[role="radio"]');
							if (
								mode === "limit" &&
								radio?.getAttribute("aria-checked") === "false"
							) {
								skipBlurCommitRef.current = true;
								window.addEventListener(
									"mouseup",
									() => {
										skipBlurCommitRef.current = false;
									},
									{ once: true },
								);
							}
						}}
					>
						<Segmented<"auto" | "limit">
							variant="pills"
							disabled={saving}
							aria-label={title}
							value={mode}
							options={[
								{
									value: "auto",
									label: t("settings.agents.workingLimit.autoCount", {
										count: room.autoMaxWorking,
									}),
								},
								{
									value: "limit",
									label: t("settings.agents.workingLimit.limit"),
								},
							]}
							onChange={(nextMode) => {
								skipBlurCommitRef.current = false;
								if (nextMode === mode) return;
								void applyLimit(
									nextMode === "auto" ? null : room.autoMaxWorking,
								);
							}}
						/>
					</div>
					{mode === "limit" && (
						<NumberField
							key={fieldKey}
							min={WORKING_AGENTS_MIN_LIMIT}
							max={WORKING_AGENTS_MAX_LIMIT}
							step={1}
							disabled={saving}
							className="h-8 w-16 text-xs"
							ariaLabel={title}
							value={limitValue}
							onCommit={(raw) => {
								if (skipBlurCommitRef.current) {
									skipBlurCommitRef.current = false;
									return;
								}
								const parsed = Number.parseInt(raw.trim(), 10);
								const normalized = Number.isNaN(parsed)
									? limitValue
									: normalizeWorkingAgentsLimit(parsed);
								if (normalized !== room.configuredMaxWorking) {
									void applyLimit(normalized);
								} else if (raw.trim() !== String(limitValue)) {
									setFieldKey((value) => value + 1);
								}
							}}
						/>
					)}
				</div>
			</SettingRow>
			{failedLimit !== undefined && (
				<div className="flex flex-wrap items-center gap-3">
					<ErrorText>{t("settings.agents.workingLimit.failed")}</ErrorText>
					<Button
						type="button"
						size="sm"
						variant="outline"
						disabled={saving}
						onClick={() => void applyLimit(failedLimit, true)}
					>
						{t("common.retry")}
					</Button>
				</div>
			)}
		</div>
	);
}
