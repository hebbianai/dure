import { useCallback, useEffect, useRef, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { NumberField } from "@/components/settings/NumberField";
import { SettingRow } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { t } from "@/lib/i18n";
import { dureBackendAuthorityChanged } from "@/lib/ipc/dureBackend";
import {
	configureHeavyTurnLimit,
	type HeavyTurnStatus,
	readHeavyTurns,
} from "@/lib/ipc/dureHeavyTurns";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	HEAVY_TURN_MAX_LIMIT,
	HEAVY_TURN_MIN_LIMIT,
	normalizeHeavyTurnLimit,
} from "@/lib/work/heavyTurnWait";

export interface HeavyTurnLimitSettingProps {
	readonly read?: () => Promise<HeavyTurnStatus | undefined>;
	readonly configure?: (
		limit: number | null,
		status: HeavyTurnStatus,
	) => Promise<HeavyTurnStatus>;
}

const defaultRead = () => readHeavyTurns(LOCAL_BACKEND_PROFILE);
const defaultConfigure = (limit: number | null, status: HeavyTurnStatus) =>
	configureHeavyTurnLimit(LOCAL_BACKEND_PROFILE, limit, status.routeAuthority);

/** Concurrent heavy-command limit in Settings › Agents (#4860).
 * Reads and updates the local backend's `heavy_turn.v1` policy; hidden when
 * the local backend predates `heavy_turn.v1` or is not mounted yet. */
export function HeavyTurnLimitSetting({
	read = defaultRead,
	configure = defaultConfigure,
}: HeavyTurnLimitSettingProps) {
	const [status, setStatus] = useState<HeavyTurnStatus | null>(null);
	const [saving, setSaving] = useState(false);
	const [failedLimit, setFailedLimit] = useState<number | null | undefined>(undefined);
	const [fieldKey, setFieldKey] = useState(0);
	const mountedRef = useRef(true);
	const skipBlurCommitRef = useRef(false);

	useEffect(() => {
		mountedRef.current = true;
		void read()
			.then((next) => {
				if (mountedRef.current && next) setStatus(next);
			})
			.catch(() => {
				// Leave the control hidden when the local backend is unavailable.
			});
		return () => {
			mountedRef.current = false;
		};
	}, [read]);

	const applyLimit = useCallback(
		async (limit: number | null, refreshFirst = false) => {
			if (!status || saving) return;
			setSaving(true);
			setFailedLimit(undefined);
			let target = status;
			try {
				if (refreshFirst) {
					const latest = await read().catch(() => undefined);
					if (!mountedRef.current) return;
					if (latest) {
						target = latest;
						setStatus(latest);
					}
				}
				let updated: HeavyTurnStatus;
				try {
					updated = await configure(limit, target);
				} catch (error) {
					if (!dureBackendAuthorityChanged(error)) throw error;
					const latest = await read();
					if (!mountedRef.current) return;
					if (!latest) throw error;
					target = latest;
					setStatus(latest);
					updated = await configure(limit, latest);
				}
				if (!mountedRef.current) return;
				setStatus(updated);
				refreshAgentRecovery(LOCAL_BACKEND_PROFILE);
			} catch {
				if (!mountedRef.current) return;
				setFailedLimit(limit);
				setFieldKey((value) => value + 1);
			} finally {
				if (mountedRef.current) setSaving(false);
			}
		},
		[configure, read, saving, status],
	);

	if (!status) return null;

	const title = t("settings.agents.heavyTurns.title");
	const mode: "auto" | "limit" = status.configuredLimit === null ? "auto" : "limit";
	const limitValue = status.configuredLimit ?? status.defaultLimit;
	const busyUnderAuto = mode === "auto" && status.hostBusy && status.defaultLimit > 1;

	return (
		<div className="flex flex-col gap-1.5" data-part="heavyTurns" data-setting={title}>
			<SettingRow
				shownTitle={<span data-part="heavyTurns">{title}</span>}
				title={title}
				desc={
					<KeepWhole
						text={t("settings.agents.heavyTurns.desc")}
						name="dure turn"
						className="rounded-sm bg-surface-sunken px-1 font-mono text-[0.88em]"
					/>
				}
				align="center"
			>
				<div className="flex items-center gap-2">
					<div
						onMouseDownCapture={(event) => {
							// Clicking Auto while editing the number field blurs the field
							// first; skip committing that abandoned draft so Auto wins.
							const target = event.target as HTMLElement | null;
							const radio = target?.closest('[role="radio"]');
							if (mode === "limit" && radio?.getAttribute("aria-checked") === "false") {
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
									label: t("settings.agents.heavyTurns.autoCount", {
										count: status.defaultLimit,
									}),
								},
								{
									value: "limit",
									label: t("settings.agents.heavyTurns.limit"),
								},
							]}
							onChange={(nextMode) => {
								skipBlurCommitRef.current = false;
								if (nextMode === mode) return;
								void applyLimit(nextMode === "auto" ? null : status.defaultLimit);
							}}
						/>
					</div>
					{mode === "limit" && (
						<NumberField
							key={fieldKey}
							min={HEAVY_TURN_MIN_LIMIT}
							max={HEAVY_TURN_MAX_LIMIT}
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
								const normalized = normalizeHeavyTurnLimit(raw, limitValue);
								if (normalized !== status.configuredLimit) {
									void applyLimit(normalized);
								} else if (raw.trim() !== String(limitValue)) {
									setFieldKey((value) => value + 1);
								}
							}}
						/>
					)}
				</div>
			</SettingRow>
			<p className="text-xs text-muted-foreground">
				{t("settings.agents.heavyTurns.priorityNote")}
			</p>
			{busyUnderAuto && (
				<p className="text-xs text-muted-foreground">
					{t("settings.agents.heavyTurns.busyNote")}
				</p>
			)}
			{failedLimit !== undefined && (
				<div className="flex flex-wrap items-center gap-3">
					<ErrorText>{t("settings.agents.heavyTurns.failed")}</ErrorText>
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
