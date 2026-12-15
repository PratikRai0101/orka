export function normalizeServiceUrl(value: string): string {
  const url = new URL(value);
  if (
    (url.protocol !== "https:" &&
      !(
        url.protocol === "http:" &&
        ["localhost", "127.0.0.1"].includes(url.hostname)
      )) ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    throw new Error("Invalid service URL");
  return url.href.replace(/\/$/, "");
}

const managedApiOrigins = ["https://api.thencee.com", "https://api.tryorka.ai"];
const managedDashboardOrigins = new Set([
  "https://app.thencee.com",
  "https://app.tryorka.ai",
  "https://dashboard.tryorka.ai",
]);

export function sameServiceUrl(left: string, right: string): boolean {
  try {
    const first = normalizeServiceUrl(left);
    const second = normalizeServiceUrl(right);
    return (
      first === second ||
      (managedApiOrigins.includes(first) && managedApiOrigins.includes(second))
    );
  } catch {
    return false;
  }
}

const expiredMessage =
  "This invite has expired. Ask the project owner for a new invite.";
const usedMessage =
  "This invite was already used or is no longer valid. Ask the project owner for a new invite.";
export const inviteExpiredOrUsedMessage =
  "This invite has expired or was already used. Ask the project owner for a new invite.";
const archivedMessage =
  "This project is archived, so its invites no longer work.";
const wrongAccountMessage = (email: string) =>
  `This invite was sent to ${email}. Sign in with that email address to join.`;

export function joinErrorMessage(error: unknown): string {
  const message = (
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : ""
  )
    .replace(/^\d{3}:\s*/, "")
    .trim();
  if (!message) return "Couldn’t join this project. Try again.";
  const wrongAccount = message.match(
    /^This invite was sent to (.+?)\. Sign in with that (?:verified )?email address to join\.?$/,
  );
  if (wrongAccount) return wrongAccountMessage(wrongAccount[1]);
  if (/^This invite has expired\./.test(message)) return expiredMessage;
  if (/^This invite was already used\b/.test(message)) return usedMessage;
  if (/^Invite expired or already used\b/.test(message))
    return inviteExpiredOrUsedMessage;
  if (/^This project is archived\b/.test(message)) return archivedMessage;
  return message;
}

export function inviteExpiry(expiresAt: string): string {
  const at = Date.parse(expiresAt);
  if (!Number.isFinite(at)) return "";
  const minutes = Math.round((at - Date.now()) / 60_000);
  if (minutes < 1) return "Expires in less than a minute.";
  if (minutes < 60)
    return `Expires in ${minutes} minute${minutes === 1 ? "" : "s"}.`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `Expires in ${hours} hour${hours === 1 ? "" : "s"}.`;
  const days = Math.round(hours / 24);
  return `Expires in ${days} day${days === 1 ? "" : "s"}.`;
}

export function parseProjectInvite(value: string): {
  token: string;
  serviceUrl?: string;
} {
  const input = value.trim();
  if (/^[a-f0-9]{48}$/.test(input)) return { token: input };
  try {
    const url = new URL(input);
    if (url.hash || url.username || url.password || input.length > 2048)
      throw new Error();
    if (url.protocol === "orka:" && url.hostname === "join" && !url.port) {
      const token = url.pathname.match(/^\/([a-f0-9]{48})$/)?.[1];
      if (
        !token ||
        [...url.searchParams.keys()].some((key) => key !== "server") ||
        url.searchParams.getAll("server").length > 1
      )
        throw new Error();
      const server = url.searchParams.get("server");
      if (server !== null) {
        const serviceUrl = normalizeServiceUrl(server);
        if (new URL(serviceUrl).pathname !== "/") throw new Error();
        return { token, serviceUrl };
      }
      return { token };
    }
    const token = url.pathname.match(/^\/join\/([a-f0-9]{48})$/)?.[1];
    if (!token || url.search) throw new Error();
    const serviceUrl = managedDashboardOrigins.has(url.origin)
      ? managedApiOrigins[0]
      : normalizeServiceUrl(url.origin);
    return { token, serviceUrl };
  } catch {
    throw new Error("Paste a valid Thencee invite link or token.");
  }
}
