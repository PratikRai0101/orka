import {
  constants,
  openSync,
  closeSync,
  fstatSync,
  readSync,
  writeFileSync,
} from "node:fs";

const schemaVersion = 1;
const failureStatuses = ["failed", "timedout", "interrupted"];
const outcomes = ["expected", "unexpected", "flaky", "skipped"];

export default class ChromiumDiagnosticsReporter {
  onBegin(_config, suite) {
    this.suite = suite;
  }

  onEnd({ status }) {
    const path = process.env.ORKA_UI_DIAGNOSTICS;
    if (!path || !failureStatuses.includes(status)) return;

    const counts = { expected: 0, unexpected: 0, flaky: 0, skipped: 0 };
    for (const test of this.suite?.allTests() ?? []) counts[test.outcome()]++;

    writeFileSync(path, JSON.stringify({ schemaVersion, status, counts }), {
      mode: 0o600,
      flag: "wx",
    });
  }
}

function readSummary(path) {
  const fd = openSync(
    path,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    // A summary is a regular file with only a handful of fixed-size fields.
    const buffer = Buffer.alloc(1024);
    if (!fstatSync(fd).isFile()) throw new Error("Expected a regular file");
    const length = readSync(fd, buffer);
    if (length === buffer.length) throw new Error("Summary is too large");
    return JSON.parse(buffer.toString("utf8", 0, length));
  } finally {
    closeSync(fd);
  }
}

function stageSummary(input, output) {
  const {
    schemaVersion: version,
    status,
    counts,
    ...extra
  } = readSummary(input);
  if (
    Object.keys(extra).length !== 0 ||
    version !== schemaVersion ||
    !failureStatuses.includes(status) ||
    !counts ||
    Object.keys(counts).length !== outcomes.length ||
    !outcomes.every((outcome) => {
      const count = counts[outcome];
      return (
        Object.hasOwn(counts, outcome) &&
        Number.isInteger(count) &&
        count >= 0 &&
        count <= 100_000
      );
    })
  ) {
    throw new Error("Invalid diagnostic summary");
  }

  const validatedCounts = Object.fromEntries(
    outcomes.map((outcome) => [outcome, counts[outcome]]),
  );
  writeFileSync(
    output,
    `${JSON.stringify({ schemaVersion, status, counts: validatedCounts })}\n`,
    {
      mode: 0o600,
      flag: "wx",
    },
  );
}

if (import.meta.main) {
  try {
    stageSummary(process.argv[2], process.argv[3]);
  } catch {
    process.exitCode = 1;
  }
}
