import { expect, test, type Page } from "./support/test.js";
import { listFrames } from "../pixel/frames.js";
import { states } from "../pixel/states.js";

const banned: [string, RegExp][] = [
  ["Orka", /\bOrka\b/],
  ["we or us", /\b(we|we’re|we're|we’ll|we've|we’ve|us|our|ours)\b/i],
  ["AI tool", /\bAI tools?\b/i],
  ["member", /\bmembers?\b/i],
  ["plans", /\bplans?\b/i],
  ["destination case", /Private Cloud|Team Shared/],
  [
    "removed screens",
    /Set up later|Resume setup|Start syncing|Background sync is off/i,
  ],
];

const drawn: [RegExp, string][] = [
  [/^(04 Pick a project|Join link|11 Background sync) · /, "Orka Public"],
  [/^07 Try a prompt · /, "Use Thencee to run our team’s review skill"],
  [/^07 Try a prompt · /, "turn what we just did into a skill"],
  [/^(10 Home|11 Background sync) · /, "Plans"],
  [/^(10 Home|11 Background sync) · /, "(Plan)"],
];

const named = new Set(
  "Thencee GitHub Claude Code Codex Cursor Windsurf Zed Cline OpenCode Gemini CLI Copilot Keychain System Settings Applications Privacy Policy Terms Security Login Items Extensions Allow Background Cloud Maya Sam Lee Alex".split(
    " ",
  ),
);

const shownText = (page: Page) =>
  page.evaluate(() => {
    const shown = (element: Element) => {
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    };
    const attributes = [
      ...document.querySelectorAll("[aria-label],[placeholder],[title],[alt]"),
    ]
      .filter(shown)
      .flatMap((element) =>
        ["aria-label", "placeholder", "title", "alt"].map(
          (name) => element.getAttribute(name) ?? "",
        ),
      );
    const controls = [
      ...document.querySelectorAll(
        "h1,h2,h3,[role=heading],button,[role=button],[role=switch],[role=radio],[role=menuitem]",
      ),
    ]
      .filter(shown)
      .flatMap((element) => [
        element.getAttribute("aria-label") ?? "",
        (element as HTMLElement).innerText,
      ]);
    return {
      text: [document.body.innerText, ...attributes].join("\n"),
      controls,
    };
  });

for (const frame of listFrames()) {
  const open = states[frame.name];
  if (!open) continue;
  test(`${frame.name} follows the copy rules`, async ({ page }) => {
    await open(page);
    if (/^0[2-8] /.test(frame.name))
      await expect(page.locator(".ob-shell__title")).toHaveText(/\?$/);
    if (frame.name.startsWith("01 Sign in"))
      await expect(page.locator("h1").first()).not.toHaveText(/\?$/);
    const { text, controls } = await shownText(page);
    const allowed = drawn
      .filter(([state]) => state.test(frame.name))
      .map(([, words]) => words);
    const checked = allowed.reduce(
      (rest, words) => rest.split(words).join(" "),
      text,
    );
    expect(
      banned.flatMap(([rule, words]) =>
        (checked.match(new RegExp(words, `${words.flags}g`)) ?? []).map(
          (found) => `${rule}: ${found}`,
        ),
      ),
    ).toEqual([]);
    const titleCase = controls
      .flatMap((label) => label.split(/\s*[·/|•\n]\s*|[.?!:]\s+| goes to /))
      .flatMap((phrase) =>
        phrase
          .trim()
          .split(/\s+/)
          .slice(1)
          .filter(
            (word) =>
              /^[A-Z][a-z]/.test(word) &&
              !named.has(word.replace(/[“”"’(),.?!:]/g, "")),
          )
          .map((word) => `${phrase.trim()} (${word})`),
      );
    expect(titleCase, "labels and headings are sentence case").toEqual([]);
  });
}
