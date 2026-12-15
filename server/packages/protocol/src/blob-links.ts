import { z } from "zod";

// Signed blob links. While GET /v2/instance advertises `blobLinks: 1`,
// POST /v2/blobs/links signs a download link for each requested blob that
// the caller may read: a desktop session or a thencee credential whose grant
// includes the project. A hash the caller can't read is listed in `missing`
// exactly like one that doesn't exist, and each hash is answered once.
//
// A link is fetched with GET and no Authorization header until `expiresAt`,
// at most 15 minutes after it was signed. Each fetch checks again that the
// account may read the blob, so a link stops working as soon as the account
// leaves the project or loses access to the item. It answers 403 once it has
// expired or was changed, and 404 when the blob is gone or unreadable; ask
// for a new link then. Downloads support Range requests.
const blobHash = z.string().regex(/^[a-f0-9]{64}$/);

export const blobLinksRequest = z
  .object({
    projectId: z.uuid(),
    hashes: z.array(blobHash).min(1).max(200),
  })
  .strict();
export type BlobLinksRequest = z.infer<typeof blobLinksRequest>;

// Clients parse the answer, so it accepts fields added later.
export const blobLink = z.object({
  hash: blobHash,
  size: z.number().int().min(0),
  url: z.url(),
  expiresAt: z.iso.datetime(),
});
export type BlobLink = z.infer<typeof blobLink>;

export const blobLinksResponse = z.object({
  links: z.array(blobLink),
  missing: z.array(blobHash),
});
export type BlobLinksResponse = z.infer<typeof blobLinksResponse>;
