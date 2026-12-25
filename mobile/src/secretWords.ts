/** The native sheets use the same catalog as Work. */
export function sheetWords(t: (key: string) => string) {
	return {
		title: t("talk.secret.title"), label: t("talk.secret.label"), visible: t("talk.secret.visible"),
		any: t("talk.secret.any"), repeated: t("talk.secret.repeated"), once: t("talk.secret.once"),
		until: t("talk.secret.until"), give: t("talk.secret.give"), giveOnce: t("team.secret.give"),
		cancel: t("chat.queue.cancel"), close: t("common.close"), placeholder: t("talk.secret.value"),
		unprotected: t("talk.secret.unprotected"),
		recording: t("talk.secret.recording"), unavailable: t("talk.secret.unavailable"),
		permission: t("talk.secret.permission"), full: t("talk.secret.full"), settled: t("talk.secret.settled"),
		invalid: t("talk.secret.invalid"), command: t("team.secret.as"), folder: t("team.secret.in"),
	};
}
