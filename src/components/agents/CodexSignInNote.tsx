import { useEffect, useId, useState } from "react";
import { t } from "@/lib/i18n";
import { codexSignInWarning } from "@/lib/ipc";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** Only mounted beside an existing login's action. Null names the local
 * default. An absent home means there is no local Codex login to check. */
export function useCodexSignInNote(home?: string | null) {
	const id = useId();
	const [read, setRead] = useState<{ home: string | null; store: "keyring" | "auto" }>();
	useEffect(() => {
		if (home === undefined) return;
		let stale = false;
		void codexSignInWarning(home).then((store) => {
			if (!stale) setRead(store ? { home, store } : undefined);
		}).catch(() => {});
		return () => { stale = true; };
	}, [home]);
	if (!read || read.home !== home) return null;
	const platform = detectDesktopPlatform();
	const store = platform === "macos" ? t("agents.signIn.keychain")
		: platform === "windows" ? t("agents.signIn.credentialManager")
		: t("agents.signIn.systemKeyring");
	return {
		id,
		line: (
			<span id={id} className="block basis-full text-xs font-normal whitespace-normal text-muted-foreground">
				{t(read.store === "auto" ? "agents.signIn.codexAuto" : "agents.signIn.codexKeyring", { store })}
			</span>
		),
	};
}

export function CodexSignInNote({ home }: { home?: string | null }) {
	return useCodexSignInNote(home)?.line ?? null;
}
