import { expect, type Locator, type Page } from "../support/test.js";

/** The hover preview card, found at page level so it does not depend on where the card is mounted. */
export const previewCard = (page: Page) => page.getByRole("tooltip");

/** Moves focus forward; WebKit, like Safari, needs Option for Tab to reach buttons. */
export const tab = (page: Page, browserName: string) =>
  page.keyboard.press(browserName === "webkit" ? "Alt+Tab" : "Tab");

/** The scrolling list body that every list row's preview card stays inside. */
export const listBody = (page: Page) => page.locator(".resource-index-body");

/**
 * Hovers `control` once it is in view. Scrolling closes previews and cancels one about to open,
 * and the browser sends the scroll event in the frame after the scroll. A plain hover that has to
 * scroll its target moves the pointer first, so that late event cancels the hover's own preview.
 */
export async function hoverInView(control: Locator) {
  await control.evaluate(async (element) => {
    const top = element.getBoundingClientRect().top;
    const scrolled = new Promise((done) =>
      addEventListener("scroll", done, { capture: true, once: true }),
    );
    element.scrollIntoView({ block: "center", behavior: "instant" });
    if (element.getBoundingClientRect().top !== top) await scrolled;
  });
  await control.hover();
}

/** Waits for the element's own running motion, entry or exit, so its box and presence are final. */
export const settled = (element: Locator) =>
  element.evaluate((node) =>
    Promise.all(
      node
        .getAnimations()
        .map((animation) => animation.finished.catch(() => {})),
    ),
  );

export async function expectWithin(inner: Locator, outer: Locator) {
  await settled(inner);
  const [box, bounds] = [
    (await inner.boundingBox())!,
    (await outer.boundingBox())!,
  ];
  expect(box.x).toBeGreaterThanOrEqual(bounds.x);
  expect(box.y).toBeGreaterThanOrEqual(bounds.y);
  expect(box.x + box.width).toBeLessThanOrEqual(bounds.x + bounds.width);
  expect(box.y + box.height).toBeLessThanOrEqual(bounds.y + bounds.height);
}

/**
 * The open preview card for `control`: visible, named by the control's `aria-describedby`, and,
 * unless `within` is null, inside `within` (the list body by default).
 */
export async function expectPreviewOf(
  page: Page,
  control: Locator,
  within: Locator | null = listBody(page),
) {
  const card = previewCard(page);
  await expect(card).toBeVisible();
  const id = await card.getAttribute("id");
  expect(id).toBeTruthy();
  await expect(control).toHaveAttribute("aria-describedby", id!);
  if (within) await expectWithin(card, within);
  return card;
}
