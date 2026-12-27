import { DureDotLogo } from "@/components/common/DureDotLogo";
import { t } from "@/lib/i18n";
import "./work-new-greeting.css";

export function WorkNewGreeting() {
	return (
		<div className="work-new-greeting" data-slot="work-new-greeting">
			<div className="work-new-greeting-content">
				<DureDotLogo className="work-new-greeting-mark" />
				<p className="m-0 px-4 text-center text-lg text-muted-foreground">
					{t("work.new.greeting")}
				</p>
			</div>
		</div>
	);
}
