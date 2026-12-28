import { createRoot } from "react-dom/client";
import { SharedProjectQuestion } from "@/components/spaces/SharedProjectQuestion";
import { setLang } from "@/lib/i18n";
import "@/index.css";

const PATHS: Record<string, string> = {
	short: "D:\\work\\app",
	long: "D:\\Projects\\Customers\\a-company-with-a-very-long-name\\2026\\website-redesign-and-shop\\packages\\checkout",
};

setLang("en");
const root = createRoot(document.getElementById("root")!);
root.render(
	<main>
		<SharedProjectQuestion path={PATHS[new URLSearchParams(location.search).get("path") ?? "long"] ?? PATHS.long} answer={() => root.unmount()} />
	</main>,
);
