export function isEnvPath(path: string): boolean {
  return path.split(/[\\/]/).some((part) => {
    const name = part.toLowerCase();
    return name === ".env" || name.startsWith(".env.") || name.endsWith(".env");
  });
}
