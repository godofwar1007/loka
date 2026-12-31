export type VerificationStatus = "pass" | "fail" | "pending";

export interface RunnerCheckRow {
  command: string;
  status: VerificationStatus;
  output: string;
  runnerVerified: boolean;
}

export interface ParsedReportChecks {
  runner: RunnerCheckRow[];
  author: Record<string, unknown>[];
}

interface RawReportCheck {
  check?: unknown;
  how?: unknown;
  result?: unknown;
  output?: unknown;
  runner?: unknown;
}

function text(v: unknown): string {
  return typeof v === "string" ? v.trim() : "";
}

function statusOf(result: string): VerificationStatus {
  const lower = result.toLowerCase();
  if (lower.startsWith("fail")) return "fail";
  if (lower.startsWith("pass")) return "pass";
  return "pending";
}

function detailFromResult(result: string): string {
  if (!result.toLowerCase().startsWith("fail")) return "";
  const idx = result.indexOf(":");
  if (idx < 0) return "";
  return result.slice(idx + 1).trim();
}

export function parseReportChecks(
  rawChecks: unknown,
  configuredVerifyCommand?: string | null,
): ParsedReportChecks {
  const entries = Array.isArray(rawChecks) ? rawChecks : [];
  const runner: RunnerCheckRow[] = [];
  const author: Record<string, unknown>[] = [];
  const configured = text(configuredVerifyCommand);

  for (const entry of entries) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
    const check = entry as RawReportCheck;
    if (check.runner === true) {
      const how = text(check.how);
      const name = text(check.check);
      const result = text(check.result);
      const output = text(check.output) || detailFromResult(result);
      runner.push({
        command: how || configured || name || "verify_command",
        status: statusOf(result),
        output,
        runnerVerified: true,
      });
      continue;
    }
    if (text(check.check)) {
      author.push(entry as Record<string, unknown>);
    }
  }

  if (runner.length === 0 && configured) {
    runner.push({
      command: configured,
      status: "pending",
      output: "",
      runnerVerified: false,
    });
  }

  return { runner, author };
}

export function withTaskVerifyCommand<T extends { kind: string; data: Record<string, unknown> | null }>(
  card: T,
  verifyCommand?: string | null,
): T {
  const cmd = text(verifyCommand);
  if (card.kind !== "report" || !cmd || !card.data) return card;
  if (text(card.data.verify_command)) return card;
  return { ...card, data: { ...card.data, verify_command: cmd } };
}
