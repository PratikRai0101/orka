import type { Page } from "@playwright/test";

/**
 * How to put the app in each designed state, keyed by the frame's name in
 * docs/onboarding-2-frames.md. Each milestone adds its own states here; a
 * frame with no entry is reported as not built yet.
 */
export type StateOpener = (page: Page) => Promise<void>;

export const states: Record<string, StateOpener> = {};
