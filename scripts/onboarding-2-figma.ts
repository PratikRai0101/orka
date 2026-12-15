/**
 * Exports every approved onboarding frame from Figma at 1x, for the pixel
 * check in tests/pixel. Needs a Figma personal access token with file read
 * access in FIGMA_TOKEN. Pass part of a frame name to export only those.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import {
  figmaFile,
  listFrames,
  referencePath,
  sizes,
  type FrameSize,
} from "../tests/pixel/frames.js";

const token = process.env.FIGMA_TOKEN;
if (!token) {
  console.error("Set FIGMA_TOKEN to a Figma token that can read the file.");
  process.exit(1);
}
const filter = process.argv[2]?.toLowerCase();
const frames = listFrames().filter(
  (frame) => !filter || frame.name.toLowerCase().includes(filter),
);
const wanted = frames.flatMap((frame) =>
  (Object.keys(sizes) as FrameSize[]).map((size) => ({
    node: frame.nodes[size],
    path: referencePath(size, frame.slug),
  })),
);
for (let start = 0; start < wanted.length; start += 40) {
  const batch = wanted.slice(start, start + 40);
  const response = await fetch(
    `https://api.figma.com/v1/images/${figmaFile()}?format=png&scale=1&ids=${batch.map(({ node }) => node).join(",")}`,
    { headers: { "X-Figma-Token": token } },
  );
  if (!response.ok) throw new Error(`Figma answered ${response.status}`);
  const { images } = (await response.json()) as {
    images: Record<string, string | null>;
  };
  for (const { node, path } of batch) {
    const url = images[node];
    if (!url) throw new Error(`Figma has no frame ${node}`);
    const image = await fetch(url);
    if (!image.ok) throw new Error(`Could not download frame ${node}`);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, Buffer.from(await image.arrayBuffer()));
    console.log(path);
  }
}
