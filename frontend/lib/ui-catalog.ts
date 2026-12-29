import { defineCatalog, validateSpec, type Spec } from "@json-render/core";
import { schema } from "@json-render/react/schema";
import { z } from "zod";

const tone = z.enum(["normal", "muted", "ok", "warn", "danger"]).nullish();
const bound = <T extends z.ZodTypeAny>(inner: T) => z.union([inner, z.record(z.string(), z.unknown())]);
const utf8Max = (max: number) => z.string().refine((value) => new TextEncoder().encode(value).length <= max);
const utf8 = (max: number) => utf8Max(max).refine((value) => value.trim().length > 0);
const diffLine = z.number().int().min(1).max(2147483647).nullish();
const diffProps = z.object({
  path: utf8(500),
  patch: utf8(12000).refine((value) => value.split("\n").length <= 160),
  summary: utf8(300),
  side: z.enum(["LEFT", "RIGHT"]).nullish(),
  line: diffLine,
  startLine: diffLine,
}).strict().superRefine((value, ctx) => {
  if (value.startLine !== null && value.startLine !== undefined && (value.line === null || value.line === undefined)) {
    ctx.addIssue({ code: "custom", path: ["startLine"], message: "startLine requires line" });
  } else if (value.startLine !== null && value.startLine !== undefined && value.line !== null && value.line !== undefined && value.startLine > value.line) {
    ctx.addIssue({ code: "custom", path: ["startLine"], message: "startLine must not exceed line" });
  }
});
const ganttDate = z.string().regex(/^\d{4}-\d{2}-\d{2}$/).refine((value) => {
  const [year, month, day] = value.split("-").map(Number);
  const date = new Date(Date.UTC(year, month - 1, day));
  return year >= 1900 && year <= 2200 && date.getUTCFullYear() === year && date.getUTCMonth() === month - 1 && date.getUTCDate() === day;
}).nullish();
const ganttRow = z.object({
  id: z.string().min(1).max(48).regex(/^[A-Za-z0-9_-]+$/),
  label: utf8(160),
  start: ganttDate,
  end: ganttDate,
  owner: utf8Max(80).nullish(),
  status: z.enum(["planned", "in-progress", "done", "blocked"]).nullish(),
  dependsOn: z.array(z.string().min(1).max(48).regex(/^[A-Za-z0-9_-]+$/)).max(8).nullish(),
}).strict();
const ganttProps = z.object({ title: utf8(120), rows: z.array(ganttRow).min(1).max(20) }).strict().superRefine((value, ctx) => {
  const ids = new Set<string>();
  for (const [index, row] of value.rows.entries()) {
    if (ids.has(row.id)) ctx.addIssue({ code: "custom", path: ["rows", index, "id"], message: "id must be unique" });
    ids.add(row.id);
    if ((row.start === null || row.start === undefined) !== (row.end === null || row.end === undefined)) {
      ctx.addIssue({ code: "custom", path: ["rows", index], message: "start and end must appear together" });
    } else if (row.start && row.end && row.end < row.start) {
      ctx.addIssue({ code: "custom", path: ["rows", index, "end"], message: "end must not precede start" });
    }
    if (row.dependsOn && new Set(row.dependsOn).size !== row.dependsOn.length) {
      ctx.addIssue({ code: "custom", path: ["rows", index, "dependsOn"], message: "dependencies must be distinct" });
    }
  }
  for (const [index, row] of value.rows.entries()) {
    for (const dependency of row.dependsOn ?? []) {
      if (dependency === row.id || !ids.has(dependency)) ctx.addIssue({ code: "custom", path: ["rows", index, "dependsOn"], message: "dependency must name another row" });
    }
  }
});
const flameProps = z.object({
  title: utf8(120),
  uploadId: z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i),
  summary: utf8(300),
}).strict();
const patchProps = z.object({
  title: utf8(120),
  uploadId: z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i),
  summary: utf8(300),
}).strict();

export const uiCatalog = defineCatalog(schema, {
  components: {
    Card: {
      props: z.object({ title: z.string().nullish(), subtitle: z.string().nullish() }),
      slots: ["default"],
      description: "A bordered box that groups children, with an optional title and subtitle",
    },
    Stack: {
      props: z.object({ direction: z.enum(["row", "column"]).nullish(), gap: z.enum(["sm", "md", "lg"]).nullish() }),
      slots: ["default"],
      description: "Lays children out in a row (wraps) or a column",
    },
    Heading: {
      props: z.object({ text: z.string() }),
      description: "A short section heading",
    },
    Text: {
      props: z.object({ text: z.string(), tone }),
      description: "A paragraph of markdown text",
    },
    Metric: {
      props: z.object({ label: z.string(), value: z.union([z.string(), z.number()]), hint: z.string().nullish(), trend: z.enum(["up", "down", "flat"]).nullish() }),
      description: "One big number or value with a label",
    },
    Progress: {
      props: z.object({ label: z.string().nullish(), value: z.number().min(0).max(100) }),
      description: "A progress bar from 0 to 100",
    },
    Badge: {
      props: z.object({ label: z.string(), tone }),
      description: "A small coloured label",
    },
    Table: {
      props: z.object({ columns: z.array(z.string()).max(8), rows: z.array(z.array(z.union([z.string(), z.number(), z.null()])).max(8)).max(50) }),
      description: "A table; every row has one cell per column",
    },
    Chart: {
      props: z.object({
        kind: z.enum(["bar", "line", "area", "pie"]).nullish(),
        title: z.string().nullish(),
        labels: z.array(z.string()).min(1).max(40),
        series: z.array(z.object({ name: z.string(), values: z.array(z.number()).min(1).max(40) })).min(1).max(5),
        unit: z.string().nullish(),
        stacked: z.boolean().nullish(),
      }),
      description: "A bar, line, area or pie chart; every series has one number per label",
    },
    Diff: {
      props: diffProps,
      description: "A read-only single-file unified diff with a plain-text summary",
    },
    Gantt: {
      props: ganttProps,
      description: "A read-only project timeline with supplied dates, dependencies and unscheduled work",
    },
    FlameGraph: {
      props: flameProps,
      description: "A read-only flame graph from an authorized Loka upload",
    },
    Patch: {
      props: patchProps,
      description: "A read-only multi-file unified git patch from an authorized Loka upload",
    },
    List: {
      props: z.object({ items: z.array(z.string()).max(30), ordered: z.boolean().nullish() }),
      description: "A bulleted or numbered list of markdown lines",
    },
    Divider: {
      props: z.object({}),
      description: "A horizontal rule",
    },
    Ref: {
      props: z.object({ ref: z.string() }),
      description: "A live Loka card for quest:<id>, report:<id>, todo:<id>, msg:<id>, device:<id>, challenge:<id> or course:<id>",
    },
    Link: {
      props: z.object({ label: z.string(), href: z.string() }),
      description: "An https link that opens in a new tab",
    },
    Button: {
      props: z.object({ label: z.string(), variant: z.enum(["primary", "secondary", "danger"]).nullish() }),
      description: "A button; bind on.press to an action",
    },
    TextInput: {
      props: z.object({ label: z.string(), value: bound(z.string()).nullish(), placeholder: z.string().nullish(), multiline: z.boolean().nullish() }),
      description: "A text field; bind value with {\"$bindState\": \"/path\"}",
    },
    Select: {
      props: z.object({ label: z.string(), value: bound(z.string()).nullish(), options: z.array(z.string()).max(20) }),
      description: "A dropdown; bind value with {\"$bindState\": \"/path\"}",
    },
    Checkbox: {
      props: z.object({ label: z.string(), checked: bound(z.boolean()).nullish() }),
      description: "A checkbox; bind checked with {\"$bindState\": \"/path\"}",
    },
  },
  actions: {
    reply: {
      params: z.object({ text: z.string() }),
      description: "Send text to the agent as the person's answer",
    },
    submit: {
      params: z.object({ label: z.string().nullish() }),
      description: "Send every value in state to the agent as the person's answer",
    },
  },
});

export const UI_LIMITS = { bytes: 32768, elements: 80 };

const ACTIONS = new Set(["reply", "submit", "setState", "pushState", "removeState", "validateForm"]);
const DATA_ONLY = new Set(["Diff", "FlameGraph", "Patch"]);

function bindings(on: unknown): { action?: unknown }[] {
  if (!on || typeof on !== "object") return [];
  return Object.values(on as Record<string, unknown>).flatMap((b) => (Array.isArray(b) ? b : [b])) as { action?: unknown }[];
}

export function checkUiSpec(raw: unknown): Spec | null {
  if (!raw || typeof raw !== "object") return null;
  if (JSON.stringify(raw).length > UI_LIMITS.bytes) return null;
  const given = raw as Spec;
  if (typeof given.root !== "string" || !given.elements || typeof given.elements !== "object" || Array.isArray(given.elements)) return null;
  const filled: Spec["elements"] = {};
  for (const [key, el] of Object.entries(given.elements)) {
    if (!el || typeof el !== "object") return null;
    filled[key] = { ...el, props: el.props ?? {}, children: el.children ?? [] };
  }
  const spec: Spec = { ...given, elements: filled };
  const elements = Object.values(spec.elements);
  if (!elements.length || elements.length > UI_LIMITS.elements || !spec.elements[spec.root]) return null;
  const components = uiCatalog.data.components as Record<string, { props: z.ZodTypeAny }>;
  for (const el of elements) {
    const def = components[el.type];
    if (!def || !def.props.safeParse(el.props ?? {}).success) return null;
    if (DATA_ONLY.has(el.type) && el.on && Object.keys(el.on).length > 0) return null;
    if (bindings((el as { on?: unknown }).on).some((b) => typeof b?.action !== "string" || !ACTIONS.has(b.action))) return null;
  }
  if (!validateSpec(spec).valid) return null;
  return spec;
}
