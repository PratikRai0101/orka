export function fileManagerAction(platform?: string) {
  return platform === "linux" || platform === "windows"
    ? "Open in file manager"
    : "Show in Finder";
}
