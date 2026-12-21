Chromium evidence for Dure #2856, desktop New.

These are captures of the production frontend and production Work components over canned backend responses. No agent or provider was started. They are browser evidence, not native-app evidence.

The app captures show the full first-start frontend. The Work fixtures show an empty draft, project draft, run menu, 440 CSS-pixel layout, and account-limit refusal, each in light and dark. The setup-guide capture accompanies an interaction proof covering keyboard use, copying guidance, retained text, and the identical request on retry.

Reproduce with `pnpm ui:capture app`, `pnpm ui:capture work-new`, and `node scripts/qa/provider-setup-guidance.mjs` in the desktop implementation branch. Native smoke was attempted through the existing disposable-root runner but storage admission refused the cold build.
