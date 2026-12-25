/** The native sheets use the same catalog as Work. */
export function sheetWords(t: (key: string) => string) {
	return {
		title: t("talk.secret.title"), label: t("talk.secret.label"), visible: t("talk.secret.visible"),
		any: t("talk.secret.any"), repeated: t("talk.secret.repeated"), once: t("talk.secret.once"),
		until: t("talk.secret.until"), give: t("talk.secret.give"), giveOnce: t("team.secret.give"),
		cancel: t("chat.queue.cancel"), close: t("common.close"), placeholder: t("talk.secret.value"),
		unprotected: t("talk.secret.unprotected"),
		recording: t("talk.secret.recording"),
		elsewhere: t("team.secret.elsewhere"), elsewhereUnnamed: t("team.secret.elsewhereUnnamed"),
		valueShort: t("team.secret.valueShort"), valueLong: t("team.secret.valueLong"),
		valueLines: t("team.secret.valueLines"), valueControl: t("team.secret.valueControl"),
		permission: t("talk.secret.permission"), full: t("talk.secret.full"), settled: t("talk.secret.settled"),
		invalid: t("talk.secret.invalid"), command: t("team.secret.as"), folder: t("team.secret.in"),
	};
}
