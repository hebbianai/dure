import { useId } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useBackendCommandMessages } from "@/components/settings/useBackendsPageState";
import { knownServerPhones } from "@/components/settings/useServerPhones";
import { Switch } from "@/components/ui/switch";
import { listOf, t } from "@/lib/i18n";
import { backendProfileIds, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { PairedDevice } from "@/lib/ipc/system";
import type { BackendHostRow } from "@/lib/platform/backendHostRows";

export function BackendCommandMessages({
	profileId,
	known,
	rows,
	nameOf,
	phones,
}: {
	profileId: string;
	known: readonly DureBackendProfileSummary[];
	rows: readonly BackendHostRow[];
	nameOf: (id: string) => string;
	phones: readonly PairedDevice[];
}) {
	const id = useId();
	const profiles = backendProfileIds(profileId, known);
	const { enabled, setEnabled } = useBackendCommandMessages(profiles, known);
	const together = rows.filter((row) => row.kind === "backend" && profiles.has(row.backend.profileId));
	const others = together.flatMap((row) =>
		row.kind === "backend" && row.backend.profileId !== profileId ? [nameOf(row.backend.profileId)] : [],
	);
	// Prefer a server's own list, including an empty one, over a phone's report.
	const listed = [...profiles].map(knownServerPhones).find((devices) => devices !== undefined);
	const direct = listed ?? phones.filter((phone) =>
		phone.held_hosts?.some(({ box_id }) => together.some(({ host }) => host?.id === box_id)),
	);
	return (
		<div className="flex items-start justify-between gap-3">
			<div className="flex min-w-0 flex-col gap-1 wrap-anywhere">
				<label htmlFor={id} className="text-sm font-medium">
					{t("settings.backends.commandMessages.label")}
				</label>
				<div id={`${id}-details`} className="space-y-1 text-xs text-muted-foreground">
					<p>
						<KeepWhole
							text={t("settings.backends.commandMessages.description")}
							name="dure notify"
							className="rounded-sm bg-surface-sunken px-1 font-mono text-[0.88em]"
						/>
					</p>
					{others.length > 0 && (
						<p>
							{t(
								enabled
									? "settings.backends.commandMessages.offTogether"
									: "settings.backends.commandMessages.onTogether",
								{ host: listOf(others) },
							)}
						</p>
					)}
					{direct.length > 0 && (
						<p>
							{t(
								direct.length === 1
									? "settings.backends.commandMessages.direct.one"
									: "settings.backends.commandMessages.direct.other",
								{ phones: listOf(direct.map(({ label }) => label)), server: nameOf(profileId) },
							)}
						</p>
					)}
				</div>
			</div>
			<Switch id={id} aria-describedby={`${id}-details`} checked={enabled} onCheckedChange={setEnabled} />
		</div>
	);
}
