# Memory consolidation with JEV

## Learned-memory sync

Orka compares the uploader’s base snapshot, the accepted memory and the incoming text under the project transaction lock. It applies independent additions and uncontested deletions locally in the planner, and deduplicates identical edits. Replacements, overlapping changes and different concurrent insertions at the same position go to JEV. The provider receives the base, current and incoming text of each disputed span in a batch. It also receives whether the server has the common base and which text came from the shared head or the submitted edit. These roles travel with their text when Orka reverses the input order. The instructions ask JEV to compare both edits against the base, distinguish their subjects and scopes, and preserve binding exceptions. The prompt asks JEV to keep one copy of equivalent facts. Contradictions in unrelated files or independent additions at different positions fall outside this comparison.

A curated memory can bind to another readable memory in its repository and scope through `memory.mirrorOf` when it is created. Its file must match the source revision exactly. When the source and proposed data agree the write records the source resource ID and revision. Stored Markdown remains compatible with ordinary clients. Resource or server arrival times alone do not establish which wording is authoritative.

The server uses JEV 1.13.0 for eligible disputed passages. It can keep the accepted text, use the incoming text, retain both compatible values, or abstain. An abstention leaves the conflict to the edit-time setting or a quiet hold. Intermediate decisions require agreement with a second presentation in which the versions trade places, under the same five-second deadline. A provider failure leaves the original upload queued for retry.

### Prefer the latest memory edit

Desktop enables **Prefer newer memory edits** by default. For a learned-memory conflict that would otherwise be held, this setting lets the later edit supply the disputed text. Orka preserves independent edits from both versions and any decisions the planner already made. This applies to new authorized publications with a shared base and matching repository and scope. Suggestions, instruction files, deletions, and mirrors keep their existing handling. A timestamp decides order and carries no evidence score.

Clients using `memoryDecision=2` on `POST /v2/sync/push` or `POST /v2/sharing/selected` can supply `memoryEditedAtMs` as a positive Unix timestamp in milliseconds captured from the local file with the upload. They add `memoryConflict=newest` to enable the tie-break. Both valid timestamps must be present and unequal. Unknown or future timestamps leave the hold in place. The server records a valid edit time with accepted content even when the tie-break is disabled. Re-uploading the same text retains its previous edit time. An ordinary successful publication acknowledges a time-based decision using the standard receipt.

Orka records when a publication depends on a timestamp. Those bytes cannot settle an existing hold as independent proof on the target or on a designated source. Metadata edits and exact mirror copies preserve that provenance. A publisher can establish new evidence by independently publishing changed bytes or explicitly reaffirming the exact current version.

### Quiet holds

An ambiguous learned-memory upload saves the original submission and both complete alternatives in the existing governance store. Uncontested edits are retained in both variants. The active resource stays at its previously accepted revision. There is no owner task or decision notification. The author and authorized project owner can inspect the retained versions by the original request ID. Ordinary suggestions for publication and governed instruction files keep their existing permission checks.

The server omits the disputed memory and its derived context from agent context while a publisher's hold is outstanding. A hold from a suggestion-only author cannot suppress an accepted memory. Sync returns the currently visible affected resource IDs in `heldMemoryIds`. This list is authoritative after permission changes or a later source update.

Each retained conflict records an evidence score. A score of `0` means there is no matching evidence, or direct citations disagree. A score of `1` means a readable same-scope citation supports an alternative, or the designated source matches without a qualifying revision. Both scores keep the hold.

A score of `2` closes the hold. Orka looks for independently published proposal bytes on the same target, or a newer exact revision of its designated source. It checks the target's recorded source revision, repository, scope and current permissions. A metadata edit can preserve earlier proof. To identify a source confirmation, Orka checks up to 16 prior source snapshots for an actual content change or an exact re-publication against the previous revision. For an identical manifest, the stored request hash must match the exact upload from a registered device of that publisher. It can release the accepted bytes or publish the exact proposed bytes against the still-pinned target. If source and target already adopted an identical composition containing both complete alternatives, Orka can close the old hold without publishing another revision.

The server checks for evidence when the hold is created, on an upload retry, on authorized request inspection, and when a linked record changes. Normal project sync also checks up to 16 previously unscored holds per pull. The live request reports `evidenceScore` and `evidenceReason`. An original upload receipt keeps its score at the time of the upload. Earlier receipts can omit the fields. Records already closed before scoring also keep their terminal disposition without an inferred score. If the first lookup has already confirmed the accepted copy, the retention acknowledgment carries score `2`, the current accepted resource revision and the effective `withholdContext` flag.

A service with the `memoryHold: 1` capability accepts `POST /v2/sync/push?memoryDecision=2`. A held upload returns HTTP 200 with `memoryDecision.status` set to `held` and its stable `requestId`. Selected sharing with the same option returns `{status: "held", receipt}`. Earlier clients receive their compatible closed, unpublished result. A client already watching a pending request sees a terminal author-only summary without an unread notification. Existing pending and stale memory reviews become passive on upgrade. The foreground owner-approval operation cannot publish a held variant.

### Provider configuration and failures

The shared server settings are `MEMORY_JEV_ENABLED` (default `true`) and `JEV_API_KEY` (`TYPESAFE_API_KEY` is the compatibility alias). Set the key only on the server. For learned memories, more than 128 disputed spans or over 24,000 serialized span bytes retains the competing versions without a provider call. Disabled or unavailable inference and invalid responses on inputs within the limits defer the upload for retry. The provider gets a five-second total deadline with at most one retry for a transient failure. Whole-resource deletions use the existing version and permission checks.

## Four-choice memory shadow pilot

An operator can set `MEMORY_JEV_SHADOW_ENABLED=true` in either deployment to sample an additional evaluation after a committed memory decision. The default is `false`. The pilot requires the existing JEV configuration and an enabled authoritative resolver. Changes take effect when the API process restarts. The provider, credentials and model are the same ones configured for memory consolidation.

The foreground learned-memory policy and any resulting hold determine the stored content, event and receipt. The optional sample repeats the four-choice judgment for an automatic learned-memory decision. After a direct memory mutation commits, a background worker may send the disputed spans to JEV. The wire state contains only each hunk's base, current and proposed text. A single-hunk episode uses those three fields directly. Multi-hunk episodes use an indexed list and one named question per hunk. The worker offers four exact choices, `keep_current`, `accept_incoming`, `keep_both` and `ask`. A winning probability below 0.65 or a lead below 0.15 produces `ask`. The observer supplies no further input to the sync or review workflow. Deterministic edits, review previews, rejected writes and retries of a committed receipt never start an extra provider call.

Each API process runs one worker with eight buffered episodes. Each episode is limited to eight disputed hunks and 24,000 bytes of serialized hunk state. The worker starts at most 60 requests in each hour window, makes one attempt per episode and applies a five-second deadline. Queue saturation and the budget can drop observations. The in-memory queue and budget restart with the process; a stopped process may lose samples. Disabling the flag on restart stops collection.

For an evaluated episode the API logs `memory_shadow_episode` with policy version, an opaque episode key and ordered lists of authoritative and shadow choices, or a fixed unavailable status on failure. The key is the lowercase SHA-256 of Orka canonical JSON for `["memory_shadow_v1", projectId, authorId, requestId]`, allowing an authorized operator to join a receipt locally. The log omits original identifiers, content, paths, titles, probabilities and provider response bodies. `memory_shadow_counts` reports interval changes in committed episodes, queue overflow, budget exclusions, oversize episodes, writes without a confirmed commit authoritative uncertainty/failure attempts and samples dropped during graceful shutdown. Multiple attempts can belong to one uncommitted edit. Prior model agreement measures consistency; independently adjudicated outcomes are needed to estimate correctness.

For offline evaluation in the Go module, call `(*JevResolver).Shadow().Resolve(ctx, state)` with the same `conflicts` list accepted by the authoritative resolver. It returns each hunk's gated `choice`, ungated `rawChoice`, probabilities, confidence and model. The offline caller controls its call budget.

## Verification

`npm test` covers deterministic edits, multiline overlaps, batched conflicts, all three resolutions, boundary insertions, provider contract validation, malformed probabilities, missing keys, uncertainty and bounded retries. `npm run test:integration` covers actual HTTP upload/push/pull, PostgreSQL transactions, blobs, snapshots, concurrent additions, receipt replay, all memory sources and outage rollback.

Live acceptance uses synthetic memory only. Provide a private JEV environment file and run:

```sh
ORKA_TEST_LIVE_JEV=true node --env-file=.runtime/jev.env --import tsx tests/acceptance/integration.ts
```

The live cases exercise a runtime correction, retaining different service scopes, rejecting an explicit unverified guess, and an update that preserves a development exception. Ordinary CI uses an injected JEV transport and does not require a paid credential. The desktop repository has a two-native-client integration test verifying consolidation, materialized files, retained outbox requests on HTTP 503, recovery and no repeated inference on settled syncs.

Protocol/core 0.3.0 is a release candidate for this change. The v2 request/resource formats and native commands remain compatible; decision metadata is additive JSON. Migration `020_unscored_memory_holds.sql` indexes earlier unscored holds and source publication receipts. The desktop pins generated packages with the actual backend commit and checksums. Branch packages do not imply that production images have been published or deployed.
