# Work place history evidence — #3256 / #3267

The same Chromium journey in two full windows, with the actual frontend and canned backend data.

- Before: main `5b92c77ca8e9134496cca2d3866e2b0bfe4055bb`, 51 observations: 46 failures and 5 correct controls.
- After: `f90d1a4429fde2db2a1993b4eaac43e2fa9c7900`, all 51 observations pass, no page errors.

Both captures use the full application stylesheet. `work-back.png` follows A → B → Back; `space-back.png` follows New → Desk → Cedar → Back. Reports include sends, reorder, removed conversations/panes, brackets, mouse Back/Forward and window isolation. The start counter remains one after history restores the newly created conversation.

This is Linux Chromium evidence, not native application evidence. The original investigation captures remain at the branch root; use `before/` and `after/` for the final paired evidence.
