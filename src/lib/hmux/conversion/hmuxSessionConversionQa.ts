import { createAccountDir } from "@/lib/ipc";
import { asParsedQaFlag, type ParsedQaFlag } from "@/lib/qa/qaFlag";
import { ensureQaLocalProject } from "@/lib/qa/qaLocalProject";
import { useStore } from "@/store";
import { runManagedCredentialCrossBindingQa } from "./managedCredentialCrossBindingQa";

export async function runHmuxSessionConversionQaFlag(
	flag: ParsedQaFlag | string,
	log: (...args: unknown[]) => void,
): Promise<void> {
	const parsed = asParsedQaFlag(flag);
	const path = parsed.pairs.get("hmuxconversion-project");
	if (!path) return;
	const project = await ensureQaLocalProject(path);
	log("hmuxconversion-project", project);
	const profileName = parsed.pairs.get("hmuxcredential-profile");
	if (!profileName) return;
	const name = profileName.trim();
	const { dir: directory } = await createAccountDir("codex", name);
	const account = useStore.getState().addAccount({
		provider: "codex",
		name,
		dir: directory,
	});
	log("hmuxcredential-profile", {
		ready: true,
		accountId: account.id,
		directory,
	});
	try {
		await runManagedCredentialCrossBindingQa(project.projectId, account, log);
	} finally {
		useStore.getState().removeAccount(account.id);
	}
}
