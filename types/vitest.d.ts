import type { ModuleMockFactory, ModuleMockOptions } from "bun:test";
import "vitest";

declare module "vitest" {
  interface VitestUtils {
    /** A synchronous factory registers the mock before the call returns. */
    mock: {
      (id: string, factory: () => Record<string, unknown>): void;
      (
        id: string,
        factory?: ModuleMockFactory | ModuleMockOptions,
      ): void | Promise<void>;
    };
  }
}
