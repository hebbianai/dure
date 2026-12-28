import { createRoot } from "react-dom/client";
import { SharedProjectQuestion } from "@/components/spaces/SharedProjectQuestion";
import { setLang } from "@/lib/i18n";
import "@/index.css";

setLang("en");
const root = createRoot(document.getElementById("root")!);
root.render(
	<main>
		<SharedProjectQuestion path="D:\work\app" answer={() => root.unmount()} />
	</main>,
);
