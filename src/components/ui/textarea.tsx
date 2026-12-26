import * as React from "react";

import { TEXT_FIELD_BASE_CLASSES } from "@/components/ui/input";
import { useUnsentText } from "@/lib/ui/unsentText";
import { cn } from "@/lib/utils";

function Textarea({
  className,
  onChange,
  holdsUnsent = true,
  ...props
}: React.ComponentProps<"textarea"> & {
  /** Whether what the person writes here is unsent until the field is cleared
   * or gone. False where its owner says so itself, or keeps text to use again. */
  holdsUnsent?: boolean;
}) {
  // Only what the person wrote here counts, not a saved text it opened with.
  const [written, setWritten] = React.useState(false);
  useUnsentText(
    holdsUnsent &&
      written &&
      (props.value === undefined || String(props.value).trim() !== ""),
  );
  return (
    <textarea
      data-slot="textarea"
      className={cn(
        TEXT_FIELD_BASE_CLASSES,
        "min-h-16 resize-y py-1.5 text-xs",
        className,
      )}
      onChange={(event) => {
        setWritten(event.target.value.trim() !== "");
        onChange?.(event);
      }}
      {...props}
    />
  );
}

export { Textarea };
