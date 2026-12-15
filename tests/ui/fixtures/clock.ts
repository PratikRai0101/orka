import type { Page } from "../support/test.js";

/**
 * Pauses the page's installed clock 5 s ahead of the page's time. The clock runs on until the
 * pause reaches the page, so a target only just ahead can already be past on a busy runner.
 * 5 s is Playwright's default `expect` timeout. Pausing jumps the clock there and fires the
 * timers due by then once.
 */
export const pauseClockAhead = async (page: Page) =>
  page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
