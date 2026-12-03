import { z } from "zod";

export const projectSource = z
  .object({
    id: z.uuid(),
    name: z.string().trim().min(1).max(128),
    removedAt: z.iso.datetime({ offset: true }).optional(),
    mergedIntoSourceId: z.uuid().optional(),
    // Hashed Git remote the source is pinned to; absent until a member
    // connects a Git checkout with a supporting desktop.
    remoteKey: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
  })
  .strict();

export const addProjectSources = z
  .object({
    projectId: z.uuid(),
    sources: z
      .array(
        projectSource.omit({
          removedAt: true,
          remoteKey: true,
          mergedIntoSourceId: true,
        }),
      )
      .min(1)
      .max(100),
  })
  .strict()
  .superRefine((input, ctx) => {
    if (
      new Set(input.sources.map((source) => source.id)).size !==
      input.sources.length
    )
      ctx.addIssue({ code: "custom", message: "Duplicate source ID" });
  });

export type ProjectSource = z.infer<typeof projectSource>;

export const removeProjectSource = z
  .object({ projectId: z.uuid(), sourceId: z.uuid() })
  .strict();

export const mergeProjectSource = z
  .object({
    projectId: z.uuid(),
    sourceId: z.uuid(),
    targetSourceId: z.uuid(),
  })
  .strict();
