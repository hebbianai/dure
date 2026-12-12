// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { currentLang, ensureLangLoaded, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
import { useAppLanguage } from "./useAppLanguage";

// The hook loads a dictionary the window lacks, and nothing in the test waits
// for that load: one still running when this file ends fails the whole run.
await ensureLangLoaded("ja");

const initialLanguage = useStore.getState().language;

afterEach(() => {
	cleanup();
	useStore.getState().setLanguage(initialLanguage);
	setLang("ko");
	document.documentElement.removeAttribute("lang");
});

// line-breaking.css keys Korean line breaking on the document's `lang`
// (#1521), so it has to follow the language the window's copy is drawn in.
it("puts the window's document in the language its copy is drawn in", async () => {
	useStore.getState().setLanguage("ko");
	renderHook(() => useAppLanguage());
	expect(document.documentElement.lang).toBe("ko");

	await act(async () => useStore.getState().setLanguage("ja"));
	expect(currentLang()).toBe("ja");
	expect(document.documentElement.lang).toBe("ja");

	// Nothing chosen reads English, whatever the OS language is.
	await act(async () => useStore.getState().setLanguage("system"));
	expect(document.documentElement.lang).toBe("en");
});
