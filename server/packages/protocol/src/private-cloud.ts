import { z } from "zod";

// The kinds automatic Only me capture saves. Lists keep this order.
export const captureKind = z.enum(["session", "skill", "memory"]);
export type CaptureKind = z.infer<typeof captureKind>;

// GET /v2/cloud/private-cloud-settings, and the answer to an update.
// `allowMcpRead` lets connected assistants and the thencee CLI use Only me
// items. `captureItems` is the account's switch for saving its items as Only
// me without being asked, and `captureKinds` the kinds that covers; both apply
// on every machine. `captureNoticeAt` is when the account first saw the notice
// about it, or null: a client captures nothing before then. An account that
// never changed a setting gets true, every kind and null. Servers before
// `itemCapture` answer with `allowMcpRead` only.
export const privateCloudSettings = z.object({
  allowMcpRead: z.boolean(),
  captureItems: z.boolean(),
  captureKinds: z.array(captureKind),
  captureNoticeAt: z.iso.datetime().nullable(),
});
export type PrivateCloudSettings = z.infer<typeof privateCloudSettings>;

// PUT or POST /v2/cloud/private-cloud-settings. Only the fields sent change,
// so an empty update changes nothing. `captureKinds` replaces the list, and a
// repeated kind counts once. `noticeSeen` records the first time the notice
// was shown; nothing moves or clears it. Clients send it only after a person
// has seen the notice on an interactive surface: the app, the Dashboard or an
// interactive thencee run, never a daemon or a hook. thencee may not send
// `allowMcpRead`. Without the Only me items, a thencee sign-in may only turn
// capture off or drop kinds: `noticeSeen`, `captureItems: true` and a kind the
// account doesn't capture yet return 403 with `not_granted`.
export const privateCloudSettingsUpdate = z
  .object({
    allowMcpRead: z.boolean().optional(),
    captureItems: z.boolean().optional(),
    captureKinds: z.array(captureKind).optional(),
    noticeSeen: z.literal(true).optional(),
  })
  .strict();
export type PrivateCloudSettingsUpdate = z.infer<
  typeof privateCloudSettingsUpdate
>;
