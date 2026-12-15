import { readFileSync } from "node:fs";

export const sizes = {
  "1160x800": { width: 1160, height: 800 },
  "1440x900": { width: 1440, height: 900 },
} as const;
export type FrameSize = keyof typeof sizes;

export interface Frame {
  /** The frame's name in Figma, which is also the name a state is opened by. */
  name: string;
  slug: string;
  section: string;
  nodes: Record<FrameSize, string>;
}

/** The happy flow repeats the states sections. Only these two frames exist nowhere else. */
const happyFlowOnly = new Set(["09 Welcome", "10 Home · First run"]);

export const slugOf = (name: string) =>
  name
    .normalize("NFKD")
    .replace(/[’']/g, "")
    .replace(/[^a-zA-Z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
    .toLowerCase();

/** Every frame to check, read from the list the designs were approved against. */
const approved = () =>
  readFileSync(
    new URL("../../docs/onboarding-2-frames.md", import.meta.url),
    "utf8",
  );

/** The Figma file the frame list names, so the two cannot disagree. */
export function figmaFile(document = approved()) {
  const named = document.match(/File key `([0-9A-Za-z]+)`/);
  if (!named) throw new Error("The frame list names no Figma file.");
  return named[1];
}

export function listFrames(document = approved()): Frame[] {
  const frames: Frame[] = [];
  let section = "";
  for (const line of document.split("\n")) {
    const heading = line.match(/^## (.+)$/);
    if (heading) {
      section = heading[1].trim();
      continue;
    }
    const row = line.match(
      /^\|\s*(.+?)\s*\|\s*`(\d+:\d+)`\s*\|\s*`(\d+:\d+)`\s*\|$/,
    );
    if (!row) continue;
    const [, name, compact, large] = row;
    if (section === "Happy flow" && !happyFlowOnly.has(name)) continue;
    frames.push({
      name,
      slug: slugOf(name),
      section,
      nodes: { "1160x800": compact, "1440x900": large },
    });
  }
  return frames;
}

export const referencePath = (size: FrameSize, slug: string) =>
  `artifacts/onboarding-2/figma/${size}/${slug}.png`;
export const capturePath = (size: FrameSize, slug: string) =>
  `artifacts/onboarding-2/app/${size}/${slug}.png`;
