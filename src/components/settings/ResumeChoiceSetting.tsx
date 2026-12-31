import { useEffect, useState } from "react";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { useResumeOptions } from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	resumePreference,
	type ResumePreference,
	type ResumePreferenceSnapshot,
} from "@/lib/ipc/dureResumeChoice";
import { PROVIDERS } from "@/types";

/** The local backend keeps this preference across updates and accounts. */
export function ResumeChoiceSetting() {
	return useResumeOptions(LOCAL_BACKEND_PROFILE) === "remember" ? <LocalPreference /> : null;
}

function LocalPreference() {
	const [snapshot, setSnapshot] = useState<ResumePreferenceSnapshot>();
	const [saving, setSaving] = useState(false);
	const [failed, setFailed] = useState(false);
	useEffect(() => {
		let current = true;
		void resumePreference().then((next) => {
			if (current) setSnapshot(next);
		}).catch(() => {
			// A backend that predates the preference has no setting to show.
		});
		return () => { current = false; };
	}, []);
	if (!snapshot) return null;
	const title = t("agents.resumeChoice.title", { provider: PROVIDERS.claude.label });
	return (
		<SettingsSection className="gap-2">
			<SettingRow title={title} shownTitle={<span data-part="resumeChoice">{title}</span>} desc={t("agents.resumeChoice.effect", { provider: PROVIDERS.claude.label })} />
			<Segmented<ResumePreference>
				variant="pills"
				aria-label={title}
				value={snapshot.choice}
				disabled={saving}
				options={[
					{ value: "ask", label: t("agents.resumeChoice.ask") },
					{ value: "summary", label: t("agents.resumeChoice.summary") },
					{ value: "full", label: t("agents.resumeChoice.full") },
				]}
				onChange={(choice) => {
					if (saving || choice === snapshot.choice) return;
					setSaving(true);
					setFailed(false);
					void resumePreference({ previous: snapshot, choice })
						.then(setSnapshot)
						.catch(async () => {
							setFailed(true);
							await resumePreference().then(setSnapshot).catch(() => {});
						})
						.finally(() => setSaving(false));
				}}
			/>
			{failed && <ErrorText>{t("agents.resumeChoice.failed")}</ErrorText>}
		</SettingsSection>
	);
}
