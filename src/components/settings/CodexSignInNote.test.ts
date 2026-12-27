import { globSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";

it("requests the Codex warning only in account settings", () => {
	const readers = globSync("src/**/*.{ts,tsx}")
		.filter((file) => !file.includes(".test.") && /codexSignInWarning|CodexSignInNote|useAccountActions/.test(readFileSync(file, "utf8")))
		.map((file) => file.replace(/\\/g, "/")).sort();
	expect(readers).toEqual([
		"src/components/settings/AccountActions.tsx",
		"src/components/settings/AccountsPage.tsx",
		"src/lib/ipc/system.ts",
	]);
});

it.each([
	["en", ["in Keychain.", "in Windows Credential Manager.", "in the system keyring."]],
	["ko", ["키체인에", "Windows 자격 증명 관리자에", "시스템 키링에"]],
	["pt", ["conta nas Chaves.", "conta no Gerenciador de Credenciais do Windows.", "conta no chaveiro do sistema."]],
	["es", ["en el Llavero.", "en el Administrador de credenciales de Windows.", "en el llavero del sistema."]],
	["fr", ["dans le trousseau d’accès.", "dans le Gestionnaire d’identifiants Windows.", "dans le trousseau du système."]],
	["ja", ["キーチェーンに", "Windows 資格情報マネージャーに", "システムのキーリングに"]],
	["zh", ["在 钥匙串 中", "在 Windows 凭据管理器 中", "在 系统密钥环 中"]],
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
		const title = t("agents.signIn.againQuestion", { account: "Studio" });
		expect(title).toContain("Studio");
		if (lang === "en") expect(title).toBe("Sign in to “Studio” again?");
		if (lang === "ko") {
			const store = names[1];
			expect(t("agents.signIn.codexKeyring", { store })).toBe(
				"Codex가 이 로그인을 Windows 자격 증명 관리자에 저장합니다. 다시 로그인을 시작하고 끝내지 않으면 계정에서 로그아웃됩니다.",
			);
			expect(t("agents.signIn.codexAuto", { store })).toBe(
				"Codex가 이 로그인을 Windows 자격 증명 관리자에 저장할 수 있습니다. 다시 로그인을 시작하고 끝내지 않으면 계정에서 로그아웃될 수 있습니다.",
			);
		}
		for (const [index, store] of names.entries()) {
			expect(t("agents.signIn.codexKeyring", { store })).toContain(phrases[index]);
			expect(t("agents.signIn.codexAuto", { store })).toContain(phrases[index]);
			for (const key of ["agents.signIn.codexKeyring", "agents.signIn.codexAuto"] as const) {
				expect(t(key, { store })).not.toMatch(/cancel|취소|annul|キャンセル|取消/i);
			}
		}
	} finally {
		setLang(previous);
	}
});
