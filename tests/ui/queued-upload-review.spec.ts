import { test, expect, type Page } from "./support/test.js";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

async function loadFixture(
  page: Page,
  planUnavailable?: "deleted" | "missing",
) {
  await syncAttentionFixture(page, { planUploadReview: true, planUnavailable });
  await page.goto("/");
}

async function openReview(page: Page) {
  await page.locator(".workspace-header .sync-status").click();
  const row = page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .getByRole("list", { name: "Product" })
    .getByRole("listitem")
    .filter({ hasText: "Release checklist" });
  await expect(row).toContainText("Shared version changed since you queued it");
  await row
    .getByRole("button", { name: "Review Release checklist", exact: true })
    .click();
  return page.getByRole("dialog", {
    name: "Review queued upload",
    exact: true,
  });
}

for (const width of [1160, 900])
  test(`failed Plan upload reviews the frozen snapshot against the shared version at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await loadFixture(page);
    const review = await openReview(page);
    await expect(review).toContainText("Shared version 3");
    await expect(review).toContainText("Queued snapshot");
    await expect(review).toContainText("Shared milestone");
    await expect(review).toContainText("Queued milestone");
    await expect(review).toContainText("later local edits are not included");
    const submit = review.getByRole("button", {
      name: "Queue reviewed update",
      exact: true,
    });
    await expect(submit).toBeEnabled();
    await expect(submit).toBeInViewport();
    await page.screenshot({ path: info.outputPath(`review-${width}.png`) });
    await submit.dblclick();
    await expect(review).toHaveCount(0);
    const retries = await page.evaluate(() =>
      window.attentionFixture.calls.filter(
        (call) =>
          call.name === "resource_command" &&
          call.args?.action === "retry-upload",
      ),
    );
    expect(retries).toHaveLength(1);
    expect(retries[0].args?.input).toMatchObject({
      projectId: "one",
      resourceId: "plan",
      uploadId: "plan-upload",
      previewToken: "review-1",
    });
  });

test("a consumer reviews a queued upload but can’t queue it again", async ({
  page,
}) => {
  await syncAttentionFixture(page, { planUploadReview: true, consumer: true });
  await page.goto("/");
  const review = await openReview(page);
  await expect(review).toContainText("Queued milestone");
  await expect(review).toContainText(
    "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
  );
  await expect(review).toContainText(
    "This snapshot won’t be sent. Ask the project’s Owner or an Admin to make you a contributor, then open this review again and queue it.",
  );
  const actions = review.locator(".ui-modal-footer").getByRole("button");
  await expect(actions).toHaveText(["Close"]);
  await expect(actions).toHaveClass(/ui-button--secondary/);
  await actions.click();
  await expect(review).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      window.attentionFixture.calls.filter(
        (call) => call.args?.action === "retry-upload",
      ),
    ),
  ).toEqual([]);
});

test("a consumer’s plan review loads when tried again after the service failed", async ({
  page,
}) => {
  await syncAttentionFixture(page, { planUploadReview: true, consumer: true });
  await page.goto("/");
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = true;
  });
  const review = await openReview(page);
  // The native error's text, as Tauri gives it.
  await expect(review.getByRole("alert")).toHaveText(
    "Cloud unavailable; local work stays queued",
  );
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = false;
  });
  await review
    .getByRole("button", { name: "Review latest version", exact: true })
    .click();
  await expect(review).toContainText("Queued milestone");
  await expect(review).toContainText("This snapshot won’t be sent.");
  await expect(
    review.locator(".ui-modal-footer").getByRole("button"),
  ).toHaveText(["Close"]);
});

test("a consumer can still keep a queued memory as a private draft", async ({
  page,
}) => {
  await syncAttentionFixture(page, {
    memoryUploadReview: "held",
    consumer: true,
  });
  await page.goto("/");
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = true;
  });
  await page.locator(".workspace-header .sync-status").click();
  await page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .getByRole("listitem")
    .filter({ hasText: "Release notes" })
    .getByRole("button", { name: "Review Release notes", exact: true })
    .click();
  const review = page.getByRole("dialog", { name: "Review queued upload" });
  const actions = review.locator(".ui-modal-footer").getByRole("button");
  // An action beside it makes the dismiss Cancel, as for everyone else.
  const cancel = review.getByRole("button", { name: "Cancel", exact: true });
  await expect(review.getByRole("alert")).toHaveText(
    "A sync or project operation is in progress. Wait for it to finish and try again.",
  );
  await expect(actions).toHaveText(["Review latest version", "Cancel"]);
  await expect(cancel).toHaveClass(/ui-button--tertiary/);
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = false;
  });
  await review
    .getByRole("button", { name: "Review latest version", exact: true })
    .click();
  await expect(review).toContainText("rollback steps");
  // The retry unmounts, so focus waits on the dismiss, which stays.
  await expect(cancel).toBeFocused();
  await expect(review).toContainText(
    "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
  );
  await expect(actions).toHaveText(["Cancel", "Keep as private draft"]);
  await expect(cancel).toHaveClass(/ui-button--tertiary/);
  await review
    .getByRole("button", { name: "Keep as private draft", exact: true })
    .click();
  await expect(review).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      window.attentionFixture.calls
        .map((call) => call.args?.action)
        .filter(
          (action) =>
            action === "retry-upload" || action === "keep-upload-local",
        ),
    ),
  ).toEqual(["keep-upload-local"]);
});

test("long changed lines wrap inside the review", async ({ page }) => {
  await syncAttentionFixture(page, {
    planUploadReview: true,
    queuedPlanContent:
      "Before publishing, attach the acceptance report and send the reviewed change to the release owner.\n",
  });
  await page.goto("/");
  const review = await openReview(page);
  const code = review.locator("code[data-code]");
  await expect(code).toContainText("release owner.");
  const horizontalOverflow = await code.evaluate(
    (node) => node.scrollWidth - node.clientWidth,
  );
  expect(horizontalOverflow).toBeLessThanOrEqual(1);
});

test("cancel preserves the failed upload and restores a usable focus target", async ({
  page,
}) => {
  await loadFixture(page);
  const review = await openReview(page);
  await expect(review).toContainText("Queued milestone");
  await review.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(review).toHaveCount(0);
  await expect(page.locator('button[data-resource-id="plan"]')).toBeFocused();
  const state = await page.evaluate(() => ({
    upload: window.attentionFixture.state.outbox[0],
    writes: window.attentionFixture.calls.filter(
      (call) => call.args?.action === "retry-upload",
    ),
  }));
  expect(state.upload.error).toMatch(/^409:/);
  expect(state.writes).toEqual([]);
});

test("a stale review is invalidated and must be refreshed before another submit", async ({
  page,
}) => {
  await loadFixture(page);
  const review = await openReview(page);
  await page.evaluate(() => {
    window.attentionFixture.uploadReviewFailure =
      "The shared plan or queued upload changed. Review the latest versions again.";
  });
  await review
    .getByRole("button", { name: "Queue reviewed update", exact: true })
    .click();
  await expect(review.getByRole("alert")).toContainText(
    "Review the latest versions again",
  );
  await expect(
    review.getByRole("button", { name: "Queue reviewed update", exact: true }),
  ).toBeDisabled();
  await page.evaluate(() => {
    window.attentionFixture.uploadReviewFailure = undefined;
  });
  await review
    .getByRole("button", { name: "Review latest version", exact: true })
    .click();
  await expect(
    review.getByRole("button", { name: "Queue reviewed update", exact: true }),
  ).toBeEnabled();
  await review
    .getByRole("button", { name: "Queue reviewed update", exact: true })
    .click();
  await expect(review).toHaveCount(0);
  const tokens = await page.evaluate(() =>
    window.attentionFixture.calls
      .filter((call) => call.args?.action === "retry-upload")
      .map(
        (call) => (call.args?.input as { previewToken: string }).previewToken,
      ),
  );
  expect(tokens).toEqual(["review-1", "review-2"]);
});

test("offline preview can be retried without sending or losing the queued snapshot", async ({
  page,
}) => {
  await loadFixture(page);
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = true;
  });
  const review = await openReview(page);
  await expect(review.getByRole("alert")).toHaveText(
    "Cloud unavailable; local work stays queued",
  );
  await expect(
    review.getByRole("button", { name: "Queue reviewed update", exact: true }),
  ).toBeDisabled();
  await page.evaluate(() => {
    window.attentionFixture.failUploadPreview = false;
  });
  await review
    .getByRole("button", { name: "Review latest version", exact: true })
    .click();
  await expect(review).toContainText("Queued milestone");
  await expect(
    review.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  await review.getByRole("button", { name: "Cancel", exact: true }).click();
  expect(
    await page.evaluate(() =>
      window.attentionFixture.calls.some(
        (call) => call.args?.action === "retry-upload",
      ),
    ),
  ).toBe(false);
});

test("the Plan item menu exposes the same reviewed-upload action", async ({
  page,
}) => {
  await loadFixture(page);
  await page.getByRole("button", { name: /^Plans\b/ }).click();
  await page
    .getByRole("button", { name: "Actions for Release checklist", exact: true })
    .click();
  await page
    .getByRole("menuitem", { name: "Review queued upload…", exact: true })
    .click();
  const review = page.getByRole("dialog", {
    name: "Review queued upload",
    exact: true,
  });
  await expect(review).toContainText("Queued milestone");
  await review.getByRole("button", { name: "Cancel", exact: true }).click();
});

for (const unavailable of ["deleted", "missing"] as const)
  test(`a ${unavailable} shared Plan still opens upload recovery and preserves the queued snapshot`, async ({
    page,
  }) => {
    await loadFixture(page, unavailable);
    const review = await openReview(page);
    await expect(review.getByRole("alert")).toHaveText(
      "The shared plan is unavailable or its identity changed. The queued snapshot was kept.",
    );
    await expect(
      review.getByRole("button", {
        name: "Queue reviewed update",
        exact: true,
      }),
    ).toBeDisabled();
    await review.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(page.locator(".workspace-header .sync-status")).toBeFocused();
    const upload = await page.evaluate(
      () => window.attentionFixture.state.outbox[0],
    );
    expect(upload.error).toMatch(/^409:/);
  });

for (const action of ["keep", "retry"] as const) {
  test(`oversized memory review can ${action} the exact queued snapshot`, async ({
    page,
  }) => {
    await syncAttentionFixture(page, { memoryUploadReview: "held" });
    await page.goto("/");
    const status = page.locator(".workspace-header .sync-status");
    await expect(status).toHaveAccessibleName("Needs you, 1 item");
    await status.click();
    const needsYou = page
      .getByRole("dialog", { name: "Sync status and notifications" })
      .getByRole("tabpanel", { name: "Needs you 1", exact: true });
    const row = needsYou
      .getByRole("listitem")
      .filter({ hasText: "Release notes" });
    await row
      .getByRole("button", { name: "Review Release notes", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Review queued upload" });
    await expect(dialog).toContainText("rollback steps");
    await expect(dialog.getByText(/Shared version/)).toHaveCount(0);
    const keep = dialog.getByRole("button", { name: "Keep as private draft" });
    const retry = dialog.getByRole("button", { name: "Retry after upgrade" });
    await expect(keep).toBeInViewport();
    await expect(retry).toBeInViewport();
    if (action === "keep") {
      await page.evaluate(() => {
        window.attentionFixture.uploadReviewFailure =
          "Update the Thencee service to support owner review, or keep the snapshot as a private draft.";
      });
      await retry.click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Update the Thencee service",
      );
      await expect(keep).toBeEnabled();
      await keep.click();
    } else {
      await retry.dblclick();
    }
    await expect(dialog).toHaveCount(0);
    const actions = await page.evaluate(() =>
      window.attentionFixture.calls.filter(
        (call) =>
          call.args?.action === "retry-upload" ||
          call.args?.action === "keep-upload-local",
      ),
    );
    expect(actions.map((call) => call.args?.action)).toEqual(
      action === "keep"
        ? ["retry-upload", "keep-upload-local"]
        : ["retry-upload"],
    );
    for (const call of actions)
      expect(call.args?.input).toMatchObject({
        projectId: "one",
        resourceId: "memory",
        uploadId: "memory-upload",
        previewToken: "review-1",
      });
  });
}
