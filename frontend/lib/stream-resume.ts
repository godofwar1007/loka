export function streamUrl(lastSeq: number): string {
  return lastSeq > 0 ? `/api/world/stream?after=${lastSeq}` : "/api/world/stream";
}

export function newerSeq(current: number, seq: unknown): number {
  return typeof seq === "number" && Number.isFinite(seq) && seq > current ? seq : current;
}

export function resyncHead(data: string): number | null {
  try {
    const head = (JSON.parse(data) as { head?: unknown }).head;
    return typeof head === "number" && Number.isFinite(head) ? head : null;
  } catch {
    return null;
  }
}

export function resyncReason(data: string): string | null {
  try {
    const parsed: unknown = JSON.parse(data);
    if (!parsed || typeof parsed !== "object" || !("reason" in parsed)) return null;
    const { reason } = parsed;
    return typeof reason === "string" && reason.trim() ? reason.trim() : null;
  } catch {
    return null;
  }
}

export function isOrgSwitchedResync(data: string): boolean {
  return resyncReason(data) === "org_switched";
}
