import { EllipsisVertical } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { codexSignInWarning } from "@/lib/ipc";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

type CodexWarning = Awaited<ReturnType<typeof codexSignInWarning>>;

// Remember only which homes needed the space. Always read the current
// setting before showing any warning text. Null is the default login.
const homesWithWarning = new Set<string | null>();

function useCodexSignInWarning(home: string | null | undefined) {
	const [read, setRead] = useState<{ home: string | null; mode: CodexWarning }>();
	useEffect(() => {
		if (home === undefined) return;
		let current = true;
		void codexSignInWarning(home).catch(() => null).then((mode) => {
			if (!current) return;
			if (mode) homesWithWarning.add(home);
			else homesWithWarning.delete(home);
			setRead({ home, mode });
		});
		return () => { current = false; };
	}, [home]);
	if (home === undefined) return null;
	if (read?.home === home) return read.mode;
	// Only a previously visible warning gets a placeholder during the read.
	return homesWithWarning.has(home) ? undefined : null;
}

/** Reserve the wrapped line while the local read is in flight, including
 * in a narrow dialog. The row's gap separates it from the description. */
function CodexSignInNote({ mode }: { mode?: CodexWarning }) {
	const platform = detectDesktopPlatform();
	const store = platform === "macos" ? t("agents.signIn.keychain")
		: platform === "windows" ? t("agents.signIn.credentialManager")
		: t("agents.signIn.systemKeyring");
	const possible = t("agents.signIn.codexAuto", { store });
	return (
		<p
			className="grid text-meta font-normal whitespace-normal text-muted-foreground before:invisible before:col-start-1 before:row-start-1 before:content-[attr(data-reserve)]"
			data-reserve={possible}
			aria-hidden={mode === undefined}
		>
			<span className="col-start-1 row-start-1">
				{mode && (mode === "auto" ? possible : t("agents.signIn.codexKeyring", { store }))}
			</span>
		</p>
	);
}

/** Keep a deliberate sign-in in the menu when the login may be working.
 * The default account has no other actions. A confirmed sign-out already
 * has its own button on the row. */
export function useAccountActions(
	home: string | null | undefined,
	onSignIn: (() => void) | undefined,
	unknown: boolean,
	items?: ReactNode,
) {
	const mode = useCodexSignInWarning(home);
	const signInNote = mode !== null && <CodexSignInNote mode={mode} />;
	const signIn = onSignIn && home !== undefined && (mode || unknown);
	const menu = (items || signIn) && (
		<DropdownMenu>
			<DropdownMenuTrigger
				className="text-muted-foreground hover:text-foreground"
				title={t("settings.accounts.actionsMenu")}
			>
				<EllipsisVertical className="size-3.5" />
			</DropdownMenuTrigger>
			<DropdownMenuContent
				align="end"
				// Restoring focus to the trigger would blur the name editor.
				onCloseAutoFocus={(event) => event.preventDefault()}
				className="w-auto max-w-80 min-w-56"
			>
				{signIn && <DropdownMenuItem onSelect={onSignIn}>{t("common.login")}</DropdownMenuItem>}
				{signIn && items && <DropdownMenuSeparator />}
				{items}
			</DropdownMenuContent>
		</DropdownMenu>
	);
	return { signInNote, menu };
}
