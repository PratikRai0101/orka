// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { WorkspaceCacheProvider } from "./workspace-cache.js";
import { useWorkspaceQuery } from "./use-workspace-query.js";

const state = {
  profile: "work",
  user: "alice",
  config: { apiUrl: "https://work.example", syncMinutes: 5 },
};

function Value({
  revision,
  load,
}: {
  revision: number;
  load: () => Promise<string>;
}) {
  const { data, result } = useWorkspaceQuery(["value"], load, null, revision);
  return <p>{result.isError ? "Failed" : (data ?? "Loading")}</p>;
}

afterEach(cleanup);

test("a revision change during a read restarts it without reporting a failure", async () => {
  const reads: ((value: string) => void)[] = [];
  const load = () =>
    new Promise<string>((resolve) => {
      reads.push(resolve);
    });
  const tree = (revision: number) => (
    <WorkspaceCacheProvider state={state}>
      <Value revision={revision} load={load} />
    </WorkspaceCacheProvider>
  );
  const { rerender } = render(tree(1));
  await act(async () => reads[0]("First"));
  expect(await screen.findByText("First")).toBeTruthy();

  rerender(tree(2));
  await waitFor(() => expect(reads).toHaveLength(2));
  rerender(tree(3));
  await waitFor(() => expect(reads).toHaveLength(3));
  await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
  expect(screen.getByText("First")).toBeTruthy();

  await act(async () => reads[1]("Late"));
  await act(async () => reads[2]("Third"));
  expect(await screen.findByText("Third")).toBeTruthy();
  expect(screen.queryByText("Late")).toBeNull();
});
