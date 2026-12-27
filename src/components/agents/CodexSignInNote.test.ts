import { expect, it } from "vitest";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";

it.each([
	["pt", ["conta nas Chaves.", "conta no Gerenciador de Credenciais.", "conta no chaveiro do sistema."]],
	["es", ["en el Llavero.", "en el Administrador de credenciales.", "en el llavero del sistema."]],
	["fr", ["dans le trousseau d’accès.", "dans le Gestionnaire d’identifiants.", "dans le trousseau du système."]],
	["ja", ["キーチェーンに", "資格情報マネージャーに", "システムのキーリングに"]],
	["zh", ["在钥匙串中", "在凭据管理器中", "在系统密钥环中"]],
] as const)("joins both Codex warnings to each store name in %s", async (lang, phrases) => {
	const previous = currentLang();
	await ensureLangLoaded(lang);
	try {
		setLang(lang);
		const names = [
			t("agents.signIn.keychain"),
			t("agents.signIn.credentialManager"),
			t("agents.signIn.systemKeyring"),
		];
		for (const [index, store] of names.entries()) {
			expect(t("agents.signIn.codexKeyring", { store })).toContain(phrases[index]);
			expect(t("agents.signIn.codexAuto", { store })).toContain(phrases[index]);
		}
	} finally {
		setLang(previous);
	}
});
