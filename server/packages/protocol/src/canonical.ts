// Shared hashes sort JSON object keys independently of insertion order.
export function canonicalJSON(value: unknown): string {
  if (Array.isArray(value))
    return "[" + value.map(canonicalJSON).join(",") + "]";
  if (value !== null && typeof value === "object") {
    const object = value as Record<string, unknown>;
    return (
      "{" +
      Object.keys(object)
        .sort()
        .map((k) => JSON.stringify(k) + ":" + canonicalJSON(object[k]))
        .join(",") +
      "}"
    );
  }
  return JSON.stringify(value);
}
