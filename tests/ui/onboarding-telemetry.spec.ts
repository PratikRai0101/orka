import { readFileSync } from "node:fs";
import {
  cloud,
  history,
  onboardingCalls,
  onboardingCopied,
} from "./fixtures/onboarding-2.js";
import {
  invite,
  made,
  paths,
  person,
  start,
  teammates,
  usage,
  walk,
  type Path,
  type Screen,
} from "./fixtures/onboarding-walk.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const source = (file: string) =>
  readFileSync(
    new URL(`../../apps/mac/src-tauri/src/${file}`, import.meta.url),
    "utf8",
  );
const catalogue = source("product-events.txt")
  .split("\n")
  .filter((row) => row.trim() && !row.startsWith("#"))
  .map((row) => row.trim().split(/\s+/))
  .filter(([origins]) => origins.split(",").includes("desktop"))
  .map(([, name, ...dimensions]) => ({
    name,
    values: dimensions.map((dimension) =>
      dimension.slice(dimension.indexOf("=") + 1).split(","),
    ),
  }));
const signals = new Set(
  [
    ...source("desktop_usage.rs").matchAll(
      /rename = "((?:screen|feature):\w+)"/g,
    ),
  ].map(([, signal]) => signal),
);
const listed = (event: string) => {
  if (signals.has(event)) return true;
  const [name, ...parts] = event.split(":");
  const row = catalogue.find((entry) => entry.name === name);
  return (
    row !== undefined &&
    parts.length === row.values.length &&
    row.values.every((choices, index) => choices.includes(parts[index]))
  );
};
const time = /:(under_(10s|30s|1m|3m|10m)|over_10m)$/;

const settle = (page: Page) => page.waitForTimeout(1_500);
async function record(page: Page, path: Path, linger?: Screen) {
  await start(page, path);
  await walk(page, path, async (screen) => {
    if (screen === linger) await page.clock.fastForward(65_000);
    await settle(page);
  });
  await settle(page);
  return usage(page);
}
const stepEvents = (events: string[]) =>
  events
    .filter((event) => event.startsWith("onboarding_step_"))
    .map((event) => event.replace(time, ":<time>"));
const timeOn = (events: string[], step: string) =>
  events
    .filter((event) =>
      new RegExp(`^onboarding_step_(completed|skipped):${step}:`).test(event),
    )
    .map((event) => event.split(":").at(-1));
const steps = (...visited: [string, "completed" | "skipped"][]) =>
  visited.flatMap(([step, end]) => [
    `onboarding_step_shown:${step}`,
    `onboarding_step_${end}:${step}:<time>`,
  ]);

const walks: {
  name: string;
  path: Path;
  steps: string[];
  finished: string;
}[] = [
  {
    name: "team",
    path: { ...paths.team, prompt: "later" },
    steps: steps(
      ["sign_in", "completed"],
      ["profile", "completed"],
      ["setup", "completed"],
      ["projects", "completed"],
      ["sharing", "completed"],
      ["agents", "completed"],
      ["prompt", "skipped"],
      ["invite", "completed"],
      ["welcome", "completed"],
      ["background_sync", "completed"],
    ),
    finished: "onboarding_finished:team:scanned:a",
  },
  {
    name: "solo",
    path: paths.solo,
    steps: steps(
      ["sign_in", "completed"],
      ["profile", "completed"],
      ["setup", "completed"],
      ["projects", "completed"],
      ["sharing", "completed"],
      ["agents", "completed"],
      ["prompt", "completed"],
      ["welcome", "completed"],
      ["background_sync", "skipped"],
    ),
    finished: "onboarding_finished:solo:created:c",
  },
  {
    name: "invited",
    path: { ...paths.invited, agents: "skip" },
    steps: steps(
      ["sign_in", "completed"],
      ["profile", "completed"],
      ["setup", "completed"],
      ["agents", "skipped"],
      ["welcome", "completed"],
      ["background_sync", "skipped"],
    ),
    finished: "onboarding_finished:invited:none:none",
  },
];

const secrets = [
  person.email,
  person.name,
  ...person.name.split(" "),
  person.company,
  ...person.company.split(" "),
  person.code,
  person.server,
  ...teammates,
  invite.inviterName,
  ...history.flatMap(({ name, path, displayPath }) => [
    name,
    path,
    displayPath,
  ]),
  made,
  "acme",
  cloud,
  "tryorca",
  "mcp.example.test",
  "thencee.com",
  "8fK2mQ4v9",
  "/Users/",
  "~/",
  "http",
  "@",
];

for (const { name, path, steps: expected } of walks)
  test(`the ${name} walk sends shown, then completed or skipped, once for each step and in order, with time on step`, async ({
    page,
  }) => {
    test.slow();
    const lingers = path.prompt === "later";
    const events = await record(page, path, lingers ? "welcome" : undefined);
    expect.soft(stepEvents(events)).toEqual(expected);
    for (const event of events.filter((event) =>
      /^onboarding_step_(completed|skipped):/.test(event),
    ))
      expect(event).toMatch(time);
    expect(timeOn(events, "welcome")).toEqual([
      lingers ? "under_3m" : "under_10s",
    ]);
    if (lingers) expect(timeOn(events, "prompt")).toEqual(["under_3m"]);
  });

for (const { name, path, finished } of walks)
  test(`finishing the ${name} walk sends one onboarding_finished with the path, project and prompt set`, async ({
    page,
  }) => {
    test.slow();
    const events = await record(page, path);
    expect(
      events.filter((event) => event.startsWith("onboarding_finished")),
    ).toEqual([finished]);
  });

for (const { name, path } of walks)
  test(`no event on the ${name} walk carries personal data, and each is a listed name with listed values`, async ({
    page,
  }) => {
    test.slow();
    const events = await record(page, path);
    expect(
      events.filter((event) => event.startsWith("onboarding_")),
    ).not.toEqual([]);
    const copied = await onboardingCopied(page);
    expect(
      events.flatMap((event) =>
        [...secrets, ...copied]
          .filter((secret) =>
            event.toLowerCase().includes(secret.toLowerCase()),
          )
          .map((secret) => `${event} carries ${secret}`),
      ),
    ).toEqual([]);
    expect(events.filter((event) => !listed(event))).toEqual([]);
  });

test("counts are sent as zero, one or several, never as exact numbers", async ({
  page,
}) => {
  test.slow();
  const events = await record(page, paths.team);
  expect(events).toEqual(
    expect.arrayContaining([
      "onboarding_choice_made:project_count:several",
      "onboarding_choice_made:agent_count:one",
      "onboarding_choice_made:invite_count:several",
    ]),
  );
  expect(events.filter((event) => /\d/.test(event.replace(time, "")))).toEqual(
    [],
  );
});

test("a self-hosted server is sent nothing from the whole walk", async ({
  page,
}) => {
  test.slow();
  const path: Path = { ...paths.team, server: "self-hosted" };
  await record(page, path);
  expect(await onboardingCalls(page, "configure")).toContainEqual({
    config: expect.objectContaining({
      apiUrl: person.server,
      mode: "self-hosted",
    }),
  });
  expect(await onboardingCalls(page, "record_desktop_usage")).toEqual([]);
});
