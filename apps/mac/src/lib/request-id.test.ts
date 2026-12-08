// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
import { createRequestId } from "./request-id.js";

afterEach(() => {
  vi.restoreAllMocks();
});

test.each([
  {
    randomBytes: Array.from({ length: 16 }, (_, index) => 0x11 * index),
    uuid: "00112233-4455-4677-8899-aabbccddeeff",
  },
  {
    randomBytes: Array.from({ length: 16 }, () => 0xff),
    uuid: "ffffffff-ffff-4fff-bfff-ffffffffffff",
  },
])("formats cryptographic bytes as UUID v4 $uuid", ({ randomBytes, uuid }) => {
  const fill = vi
    .spyOn(crypto, "getRandomValues")
    .mockImplementation((bytes) => {
      (bytes as Uint8Array).set(randomBytes);
      return bytes;
    });

  expect(createRequestId()).toBe(uuid);
  expect(fill).toHaveBeenCalledExactlyOnceWith(expect.any(Uint8Array));
});
