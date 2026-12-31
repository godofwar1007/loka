export function orgStorageKey(prefix: string, userId: string | null | undefined, orgId?: string | null): string {
  const user = userId?.trim() || "anon";
  const org = orgId?.trim() || "";
  return org ? `${prefix}.${user}.${org}` : `${prefix}.${user}`;
}
