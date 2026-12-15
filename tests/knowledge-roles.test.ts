import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  consumerHandoffNotice,
  consumerNotice,
} from "../apps/mac/src/components/access/knowledge-roles.js";
import { writeError } from "../apps/mac/src/components/sync/sync-issues.js";

await test("a refused project handoff gives a consumer the dialog's own reason", () => {
  // The dialog explains the disabled restriction with this text, and the
  // native command returns it when the service refuses a consumer's handoff.
  const handoffs = readFileSync(
    new URL("../apps/mac/src-tauri/src/handoffs.rs", import.meta.url),
    "utf8",
  );
  const native =
    /pub\(crate\) const CONSUMER_PROJECT_HANDOFF: &str =\s*"([^"]+)";/.exec(
      handoffs,
    );
  assert.ok(native, "handoffs.rs must define CONSUMER_PROJECT_HANDOFF");
  assert.equal(native[1], consumerHandoffNotice);
});

await test("a refusal that carries the consumer code reads as a consumer's", () => {
  // The role on this Mac can lag behind the service, so the code decides.
  for (const refusal of [
    "403: knowledge_role_consumer: Resource access denied",
    "Error: 403: knowledge_role_consumer: Publishing requires permission; save a draft or submit a suggestion",
  ])
    assert.equal(writeError(refusal), consumerNotice);
  assert.equal(
    writeError("403: Resource access denied"),
    "403: Resource access denied",
  );
});
