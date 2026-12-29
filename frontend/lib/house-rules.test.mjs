import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { readRepoText, repo, repoFiles, repoListing } from "./repo-files.mjs";

const here = fileURLToPath(import.meta.url);
const CODE = new Set([".rs", ".ts", ".tsx", ".mjs", ".js", ".swift", ".css"]);
const MIRRORED = new Set([".sql", ".md", ".sh", ".yaml", ".json", ".txt"]);
const EM_DASH = String.fromCodePoint(0x2014);
const DIRECTIVE = /^\/\/\s*(@ts-expect-error|@ts-ignore|@ts-nocheck|eslint-disable[\w-]*|swiftlint:\w+)(\s+[\w@/,-]+)*$/;
const ALLOWED_PX_PREFIX = /^(?:border|border-[trblxy]|outline|ring|ring-offset|shadow|divide|divide-[xy]|decoration|underline-offset|stroke|blur|drop-shadow|backdrop-blur|rounded|bg-size|min|max)-$/;
const PIXEL_ART_FILES = new Set(["frontend/components/world/world-splash.tsx", "frontend/components/world/minimap.tsx"]);
const BASELINE_PX_CLASSES = {
  "frontend/components/world/glide.tsx": new Set(["h-[2.5px]"]),
  "frontend/components/world/in-app-browser.tsx": new Set(["translate-y-[2px]"]),
  "frontend/components/world/panels.tsx": new Set(["mt-[3px]"]),
  "frontend/components/world/runtime-controls.tsx": new Set(["translate-y-[2px]"]),
  "frontend/components/world/scope.tsx": new Set(["p-[3px]"]),
  "frontend/components/world/settings-shell.tsx": new Set(["translate-y-[2px]"]),
  "frontend/components/world/toast-kit.tsx": new Set(["h-[2px]"]),
  "frontend/components/world/todos-ui.tsx": new Set(["py-[3px]"]),
  "frontend/components/world/workbench/file-tree.tsx": new Set(["py-[3px]"]),
  "frontend/components/world/workbench/open-workshop.tsx": new Set(["translate-y-[2px]"]),
};
const ALLOWED_HEX_CLASSES = {
  "frontend/components/world/avatar-picker-modal.tsx": new Set(["text-[#261822]"]),
  "frontend/components/world/world-game.tsx": new Set(["bg-[#17361f]"]),
  "frontend/components/world/workbench/media-viewer.tsx": new Set(["bg-[#141416]", "bg-[#f5f2eb]"]),
};
const REPO_TOP_DIRS = /^(?:shared|api|agent|frontend|desktop|ios|migrations|charts|deploy|docs|infra|scripts|skills|\.claude|\.github)\/[A-Za-z0-9._/*-]+$/;

function posixRel(path) {
  return relative(repo, path).split(sep).join("/");
}

function scanLines(roots, extensions, { skip = () => false, quickCheck = null, match }) {
  const out = [];
  for (const path of repoFiles(roots, extensions)) {
    if (path === here || skip(path)) continue;
    const text = readRepoText(path);
    if (quickCheck && !quickCheck(text)) continue;
    const rel = posixRel(path);
    const lines = text.split("\n");
    for (let i = 0; i < lines.length; i++) {
      const hit = match(lines[i], rel, i + 1);
      if (hit) out.push(hit);
    }
  }
  return out;
}

function hasTrailingComment(text) {
  const match = text.match(/\s\/\/(\s|$)/);
  if (!match) return false;
  const before = text.slice(0, match.index);
  const quotes = (before.match(/(?<!\\)"/g) ?? []).length;
  const ticks = (before.match(/`/g) ?? []).length;
  return quotes % 2 === 0 && ticks % 2 === 0;
}

function isComment(text) {
  const trimmed = text.trim();
  if (DIRECTIVE.test(trimmed)) return false;
  if (/^(\/\/|\/\*|\*\/)/.test(trimmed)) return true;
  return hasTrailingComment(text) && !DIRECTIVE.test(trimmed.slice(trimmed.indexOf("//")));
}

function globToRegex(glob) {
  let out = "^";
  for (let i = 0; i < glob.length; i++) {
    const ch = glob[i];
    if (ch === "*" && glob[i + 1] === "*") {
      if (glob[i + 2] === "/") {
        out += "(?:.*/)?";
        i += 2;
      } else {
        out += ".*";
        i += 1;
      }
    } else if (ch === "*") {
      out += "[^/]*";
    } else if (ch === "?") {
      out += "[^/]";
    } else {
      out += ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
    }
  }
  return new RegExp(`${out}$`);
}

function git(args) {
  return spawnSync("git", args, { cwd: repo, encoding: "utf8" });
}

test("source code carries no comments", () => {
  const found = scanLines(["agent", "shared", "api", "frontend", "desktop", "ios"], CODE, {
    skip: (path) => path.endsWith(".generated.ts") || path.endsWith(".d.ts"),
    quickCheck: (text) => text.includes("//") || text.includes("/*") || text.includes("*/"),
    match: (text, rel, line) => (isComment(text) ? `${rel}:${line} ${text.trim().slice(0, 70)}` : null),
  });
  assert.deepEqual(found, [], "Write no comments. Rename or restructure so the code reads on its own.");
});

test("text people or agents read has no em dashes", () => {
  const surfaces = [
    { roots: ["frontend/app", "frontend/components", "frontend/lib"], extensions: new Set([".ts", ".tsx"]), skip: (p) => p.endsWith(".d.ts") },
    { roots: ["ios/App", "ios/Shared", "ios/Watch", "ios/Notify"], extensions: new Set([".swift"]) },
    { roots: ["desktop/src"], extensions: new Set([".ts", ".tsx", ".js", ".html"]) },
    { roots: ["agent/templates", "skills", "docs"], extensions: new Set([".txt", ".md"]) },
  ];
  const found = surfaces.flatMap(({ roots, extensions, skip }) =>
    scanLines(roots, extensions, {
      skip,
      quickCheck: (text) => text.includes(EM_DASH),
      match: (text, rel, line) => (text.includes(EM_DASH) ? `${rel}:${line}` : null),
    }),
  );
  assert.deepEqual(found, [], "Use a hyphen with spaces, a comma or two sentences instead of an em dash.");
});

test("nothing pulses or blinks", () => {
  const found = scanLines(["frontend/app", "frontend/components"], new Set([".tsx", ".ts", ".css"]), {
    quickCheck: (text) => text.includes("animate-") || text.includes("@keyframes"),
    match: (text, rel, line) => (/animate-(pulse|ping)\b|@keyframes\s+(pulse|blink|ping)\b/.test(text) ? `${rel}:${line}` : null),
  });
  assert.deepEqual(found, [], "Live things use Shimmer text, never pulsing or blinking dots.");
});

test("migration numbers are unique", () => {
  const names = readdirSync(join(repo, "migrations")).filter((name) => name.endsWith(".sql"));
  const numbers = names.map((name) => name.match(/^(\d{3})_[a-z0-9_]+\.sql$/)?.[1]);
  assert.ok(!numbers.includes(undefined), "migration files are named NNN_name.sql");
  assert.deepEqual(numbers.filter((n, i) => numbers.indexOf(n) !== i), [], "two migrations share a number");
});

test("applied migrations are never edited, deleted or renamed", () => {
  if (git(["rev-parse", "--verify", "--quiet", "origin/main"]).status !== 0) return;
  const mergeBase = git(["merge-base", "origin/main", "HEAD"]);
  const base = mergeBase.status === 0 ? mergeBase.stdout.trim() : "origin/main";
  const diff = git(["diff", "--name-status", base, "--", "migrations/"]);
  assert.equal(diff.status, 0, diff.stderr);
  const violations = diff.stdout
    .split("\n")
    .filter(Boolean)
    .map((line) => line.split("\t"))
    .filter(([status, file]) => /^migrations\/\d{3}_[a-z0-9_]+\.sql$/.test(file ?? "") && status !== "A")
    .map(([status, file, dest]) => `${status} ${file}${dest ? ` -> ${dest}` : ""}`);
  assert.deepEqual(violations, [], "Never edit, delete or rename an applied migration; add a new numbered NNN_name.sql file.");
});

test("world UI sizes in rem instead of arbitrary pixel classes", () => {
  const found = scanLines(["frontend/components/world"], new Set([".tsx"]), {
    skip: (path) => PIXEL_ART_FILES.has(posixRel(path)),
    quickCheck: (text) => text.includes("px]"),
    match: (text, rel, line) => {
      if (!text.includes("px]")) return null;
      const allowed = BASELINE_PX_CLASSES[rel];
      const bad = [];
      for (const m of text.matchAll(/(?:^|[\s"'`:/])(([a-z0-9-]+-)\[[0-9.]+px\])/g)) {
        const cls = m[1];
        const prefix = m[2];
        if (ALLOWED_PX_PREFIX.test(prefix)) continue;
        if (allowed?.has(cls)) continue;
        bad.push(cls);
      }
      return bad.length ? `${rel}:${line} ${bad.join(" ")}` : null;
    },
  });
  assert.deepEqual(found, [], "Size World UI in rem (Tailwind scale or [..rem]), not [..px], so large-screen scaling works.");
});

test("world UI uses shared Checkbox, WSelect and TextArea instead of native controls and resize handles", () => {
  const roots = ["frontend/components/world", "frontend/components/kits", "frontend/components/admin"];
  const found = [];
  for (const path of repoFiles(roots, new Set([".tsx"]))) {
    const rel = posixRel(path);
    if (rel.endsWith("components/world/controls.tsx")) continue;
    const text = readRepoText(path);
    if (/type="checkbox"/.test(text)) found.push(`${rel} uses a native checkbox; use Checkbox from controls.tsx`);
    if (/<select\b/.test(text)) found.push(`${rel} uses a native select; use WSelect from controls.tsx`);
    if (/type="range"/.test(text) && !rel.endsWith("components/world/video-player.tsx")) found.push(`${rel} uses a native range input; use Slider from controls.tsx`);
    if (/(?:^|[\s"'`])resize-(?:x|y|both)(?=[\s"'`])/m.test(text)) found.push(`${rel} has a drag-to-resize text box; use TextArea from controls.tsx`);
    for (const m of text.matchAll(/<textarea\b[\s\S]*?\/>/g)) {
      const viaVariable = /className=\{[A-Za-z_]\w*\}/.test(m[0]) && text.includes("resize-none");
      if (!/resize-none|aria-hidden/.test(m[0]) && !viaVariable) found.push(`${rel} has a <textarea> without resize-none; use TextArea from controls.tsx`);
    }
  }
  assert.deepEqual(found, [], "Use Checkbox, WSelect, Slider and TextArea (auto-growing, no resize corner) from controls.tsx.");
});

test("world UI uses w-* theme tokens instead of raw hex Tailwind classes", () => {
  const found = scanLines(["frontend/components/world"], new Set([".tsx"]), {
    quickCheck: (text) => text.includes("[#"),
    match: (text, rel, line) => {
      if (!text.includes("[#")) return null;
      const allowed = ALLOWED_HEX_CLASSES[rel];
      const bad = [...text.matchAll(/\b(?:bg|text|border|ring|fill|stroke)-\[#[0-9a-fA-F]+\]/g)]
        .map((m) => m[0])
        .filter((cls) => !allowed?.has(cls));
      return bad.length ? `${rel}:${line} ${bad.join(" ")}` : null;
    },
  });
  assert.deepEqual(found, [], "Use w-* tokens from frontend/app/globals.css instead of raw hex Tailwind classes.");
});

test("counts, times and costs use the interface font instead of the code font", () => {
  const offenders = scanLines(["frontend/components", "frontend/app"], new Set([".tsx"]), {
    skip: (path) => posixRel(path) === "frontend/components/world/diff-view.tsx",
    quickCheck: (text) => text.includes("tabular-nums"),
    match: (line, rel, n) => (line.includes("tabular-nums") && /(?<![\w-])font-mono/.test(line) ? `${rel}:${n}` : null),
  });
  assert.deepEqual(offenders, [], "Use tabular-nums alone. font-mono is for code, commands, paths, keys and refs.");
});

test("world UI uses ConnectionMark or StatusMark instead of colored status dots", () => {
  const found = scanLines(["frontend/components/world"], new Set([".tsx"]), {
    quickCheck: (text) => text.includes("rounded-full"),
    match: (text, rel, line) =>
      /\brounded-full\b/.test(text) && /\bbg-(?:green|red|amber|orange|emerald|yellow)-/.test(text) && /\b(?:w|h)-(?:1\.5|2|2\.5)\b/.test(text)
        ? `${rel}:${line} ${text.trim().slice(0, 100)}`
        : null,
  });
  assert.deepEqual(found, [], "Use ConnectionMark or StatusMark instead of colored status dots.");
});

test("proxy.ts skips API and webhook routes", () => {
  const proxy = readRepoText(join(repo, "frontend/proxy.ts"));
  const match = proxy.match(/matcher:\s*\[\s*"([^"]+)"\s*\]/);
  assert.ok(match, "frontend/proxy.ts must export a config.matcher");
  const pattern = match[1].replace(/\\\\/g, "\\");
  const re = new RegExp(`^${pattern}$`);
  for (const skipped of ["/api/world/me", "/api/auth/session", "/webhooks/github"]) {
    assert.ok(!re.test(skipped), `proxy.ts matcher must exclude ${skipped}`);
  }
  for (const matched of ["/app", "/world", "/login", "/docs"]) {
    assert.ok(re.test(matched), `proxy.ts matcher should include ${matched}`);
  }
  const nextConfig = readRepoText(join(repo, "frontend/next.config.mjs"));
  assert.match(nextConfig, /source:\s*['"]\/world['"]\s*,\s*destination:\s*['"]\/app['"]\s*,\s*permanent:\s*true/);
  assert.match(nextConfig, /source:\s*['"]\/world\/:path\+['"]\s*,\s*destination:\s*['"]\/app\/:path\+['"]\s*,\s*permanent:\s*true/);
});

test("CLAUDE.md references resolve to real files", () => {
  const allFiles = repoListing();
  const broken = [];
  const docFiles = ["CLAUDE.md"];
  for (const relDoc of docFiles) {
    const absDoc = join(repo, relDoc);
    const baseDir = dirname(absDoc);
    const text = readRepoText(absDoc);
    for (const m of text.matchAll(/\[[^\]]+\]\(([^)#\s]+)(?:#[^)]+)?\)/g)) {
      const target = m[1].trim();
      if (/^(?:https?:|mailto:)/.test(target)) continue;
      const fromDoc = join(baseDir, target);
      const fromRepo = join(repo, target);
      if (!existsSync(fromDoc) && !existsSync(fromRepo)) {
        broken.push(`${relDoc}: missing link target ${target}`);
      }
    }
    if (relDoc === "CLAUDE.md") {
      for (const m of text.matchAll(/`([^`\n]+)`/g)) {
        const candidate = m[1].trim().replace(/\/$/, "");
        if (!REPO_TOP_DIRS.test(candidate)) continue;
        if (candidate.includes("*")) {
          const rx = globToRegex(candidate);
          if (!allFiles.some((f) => rx.test(f))) broken.push(`${relDoc}: glob matches nothing: ${candidate}`);
        } else if (!existsSync(join(repo, candidate))) {
          broken.push(`${relDoc}: missing path ${candidate}`);
        }
      }
    }
  }
  assert.deepEqual(broken, [], "Fix stale file links in CLAUDE.md.");
});

test("agent production code routes multi-CLI dispatch through BackendRegistry", () => {
  const CLI_LITERAL = /"(?:claude|codex|cursor|omp|opencode)"/g;
  const SKIP_FILES = new Set(["agent/src/bench_live.rs", "agent/src/parity_live.rs"]);

  function stripCfgTest(source) {
    const lines = source.split("\n");
    const kept = [];
    let pendingCfgTest = false;
    let skipping = false;
    let depth = 0;
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const trimmed = line.trim();
      if (!skipping && /^#\[cfg\(test\)\]/.test(trimmed)) {
        pendingCfgTest = true;
        kept.push("");
        continue;
      }
      if (pendingCfgTest) {
        if (trimmed === "" || trimmed.startsWith("#[")) {
          kept.push("");
          continue;
        }
        pendingCfgTest = false;
        skipping = true;
        depth = 0;
      }
      if (skipping) {
        for (const ch of line) {
          if (ch === "{") depth++;
          else if (ch === "}") depth--;
        }
        kept.push("");
        if (depth <= 0 && (line.includes("}") || line.includes(";"))) {
          skipping = false;
        }
        continue;
      }
      kept.push(line);
    }
    return kept.join("\n");
  }

  function distinctClis(text) {
    return new Set(text.match(CLI_LITERAL) ?? []);
  }

  const offenders = [];
  for (const abs of repoFiles(["agent/src"], new Set([".rs"]))) {
    const rel = posixRel(abs);
    if (rel.startsWith("agent/src/cli/") || SKIP_FILES.has(rel)) continue;
    const prod = stripCfgTest(readRepoText(abs));
    if (!CLI_LITERAL.test(prod)) continue;
    CLI_LITERAL.lastIndex = 0;

    for (const m of prod.matchAll(/\bmatches!\s*\(([^;{}]*)\)/g)) {
      if (distinctClis(m[1]).size >= 2) {
        const lineNo = prod.slice(0, m.index).split("\n").length;
        offenders.push(`${rel}:${lineNo}: multi-CLI matches! switch outside agent/src/cli/`);
      }
    }

    const lines = prod.split("\n");
    for (let i = 0; i < lines.length; i++) {
      if (!/\bmatch\b[^{]*\{/.test(lines[i])) continue;
      let depth = 0;
      const clis = new Set();
      for (let j = i; j < lines.length; j++) {
        const current = lines[j];
        for (const ch of current) {
          if (ch === "{") depth++;
          else if (ch === "}") depth--;
        }
        if (depth === 1 && current.includes("=>")) {
          const armPattern = current.slice(0, current.indexOf("=>"));
          for (const cli of distinctClis(armPattern)) clis.add(cli);
        }
        if (j > i && depth <= 0) break;
      }
      if (clis.size >= 2) {
        offenders.push(`${rel}:${i + 1}: multi-CLI match switch (${[...clis].join(", ")}) outside agent/src/cli/`);
      }
    }
  }
  assert.deepEqual(
    offenders,
    [],
    "Route multi-CLI behavior through CliRuntimeAdapter/BackendRegistry in agent/src/cli/ or shared/src/backends.rs.",
  );
});
