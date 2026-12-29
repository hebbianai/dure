import { useEffect, useRef, useState } from "react";
import { FilePath } from "@/components/common/FilePath";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { ErrorText } from "@/components/ui/error-text";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { refreshWaitingReviews } from "@/lib/agents/waitingReviews";
import { currentLang, t } from "@/lib/i18n";
import { type ProjectReader, saveProjectReader } from "@/lib/ipc/dureProjects";
import { errorMessage } from "@/lib/payloadGuards";
import type { readerChoices } from "@/lib/settings/readerChoices";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { useProjectReaders } from "./useProjectReaders";

function ReaderRow({ name, initial, choices, targeted }: {
	targeted: boolean;
	name: string;
	initial: ProjectReader;
	choices: ReturnType<typeof readerChoices>;
}) {
	const row = useRef<HTMLDivElement>(null);
	// The project resolves after the dialog's initial scroll and focus.
	useEffect(() => {
		if (!targeted) return;
		const trigger = row.current?.querySelector<HTMLButtonElement>('[role="combobox"]');
		trigger?.scrollIntoView?.({ block: "center" });
		trigger?.focus({ preventScroll: true });
	}, [targeted]);
	const [setting, setSetting] = useState(initial);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const { reader, readerId, paths, ended, unavailable, question } = setting;
	const save = async (id: string) => {
		setBusy(true);
		setError(undefined);
		try {
			setSetting(await saveProjectReader(setting, id));
			refreshWaitingReviews();
		} catch (cause) {
			setError(errorMessage(cause));
		} finally {
			setBusy(false);
		}
	};
	return (
		<div ref={row} className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground [overflow-wrap:anywhere]">
			<SettingRow title={name} align="center" wrapsNarrow>
				<SelectField
					aria-label={name}
					className="w-48 max-w-full"
					contentClassName="w-max min-w-(--radix-select-trigger-width) max-w-(--radix-select-content-available-width)"
					value={readerId ?? ""}
					display={readerId && !choices.some(({ id }) => id === readerId) ? reader : undefined}
					disabled={busy}
					onValueChange={save}
				>
					<SelectOption value="">{t("common.off")}</SelectOption>
					{choices.map(({ id, label }) => (
						<SelectOption key={id} value={id} className="whitespace-normal [overflow-wrap:anywhere]">
							{label}
						</SelectOption>
					))}
				</SelectField>
			</SettingRow>
			{paths.length === 1 && paths[0] === "all files (no CODEOWNERS)" ? (
				<p>{t("sidebar.files.allFiles")}</p>
			) : (
				<ul className="flex flex-wrap gap-x-3 gap-y-1">
					{paths.map((path) => <li key={path} className="max-w-full"><FilePath path={path} className="text-xs text-muted-foreground" /></li>)}
				</ul>
			)}
			{reader && ended && <p className="text-status-warn">{t("settings.agents.reader.ended", { reader })}</p>}
			{unavailable && <p>{unavailable}</p>}
			{reader && question && (
				<p>
					{t("settings.agents.reader.question", { reader, number: question.number, time: dayAndClockIn(currentLang(), question.sinceMs, Date.now()) })}
					{question.waiting > 0 && " "}
					{question.waiting === 1 && t("settings.agents.reader.one")}
					{question.waiting > 1 && t("settings.agents.reader.more", { count: question.waiting })}
				</p>
			)}
			<ErrorText>{error}</ErrorText>
		</div>
	);
}

export function ProjectReaderSection({ readerProject }: { readerProject?: string }) {
	const { projects, rows, choices } = useProjectReaders();
	if (!rows.size) return null;
	return (
		<SettingsSection label={t("settings.agents.reader.title")} className="@container gap-4">
			<p className="text-xs text-muted-foreground">{t("settings.agents.reader.about")}</p>
			{projects.map(({ id, path, name }) => {
				const row = rows.get(path);
				if (!row) return null;
				if (typeof row === "string") return <SettingRow key={path} title={name}><ErrorText>{row}</ErrorText></SettingRow>;
				return <ReaderRow key={path} targeted={id === readerProject} initial={row} name={name} choices={choices} />;
			})}
			<p className="text-xs text-muted-foreground">{t("settings.agents.reader.outside")}</p>
		</SettingsSection>
	);
}
