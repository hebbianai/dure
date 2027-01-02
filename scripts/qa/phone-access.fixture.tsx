import { createRoot } from "react-dom/client";
import { DeviceList } from "@/components/settings/PairedDeviceList";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { PairedDevice, PhoneAccess } from "@/lib/ipc";
import "@/index.css";

const lang = new URLSearchParams(location.search).get("scene") === "ko" ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const at_ms = Date.now() - 5 * 60_000;
const redeemed = { at_ms, connected: true };
const phones: PairedDevice[] = [
	{ device_id: "waiting", label: "Luna", redeemed: { at_ms, connected: false } },
	{ device_id: "older", label: "Sage", redeemed },
	{ device_id: "earlier", label: "Cedar" },
	{ device_id: "conflict", label: "Iris", redeemed, servers: { refused: true } },
	{ device_id: "adding", label: "Maple", redeemed },
	{ device_id: "failed", label: "Pine", redeemed },
	{ device_id: "ready", label: "Nova", redeemed },
];
const host = { id: "studio", name: "", host: "studio.example.com", port: 22, user: "demo", auth: "auto" as const };
const devices: PhoneAccess[] = ["adding", "failed", "ready"].map((deviceId) => ({
	deviceId,
	hosts: [{
		id: host.id, installed: deviceId === "ready", unmanaged: false, unconfirmed: false,
		grant: deviceId === "adding" ? "adding" : deviceId === "failed" ? "notSent" : undefined,
	}],
}));

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = (cmd, args) => cmd === "mobile_pairing_access"
	? Promise.resolve({ devices, serverKeys: true })
	: canned(cmd, args);

createRoot(document.getElementById("root")!).render(
	<div className="mx-auto flex max-w-[700px] flex-col gap-3 px-6">
		<DeviceList devices={phones} hosts={[host]} onAdd={() => {}} onRevoke={() => {}} revoking={undefined} />
	</div>,
);
