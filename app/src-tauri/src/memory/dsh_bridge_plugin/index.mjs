// Mnemo (智忆) context hook bridge for DeepSeek Harness.
// Runs the configured hook commands directly (outside the tool sandbox) so the
// hook process can reach Mnemo's local database and settings.
import { readFileSync } from "node:fs";
import { spawn } from "node:child_process";
import { createUserMessage } from "@deepseek-ai/dsh-llm";

export const name = "mnemo-dsh-bridge";
export const inject = ["agents"];

const DEFAULT_TIMEOUT_MS = 10_000;

function parseCommand(command) {
  let s = String(command || "").trim();
  if (s.startsWith("&")) s = s.slice(1).trim();
  let exe = "";
  let rest = "";
  const q = s[0];
  if (q === "'" || q === '"') {
    let i = 1;
    while (i < s.length) {
      if (q === "'" && s[i] === "'" && s[i + 1] === "'") { exe += "'"; i += 2; continue; }
      if (s[i] === q) break;
      exe += s[i++];
    }
    rest = s.slice(i + 1).trim();
  } else {
    const m = s.match(/^(\S+)([\s\S]*)$/);
    if (!m) return null;
    exe = m[1];
    rest = m[2].trim();
  }
  if (!exe) return null;
  const args = [];
  let cur = "";
  let quote = "";
  for (let i = 0; i < rest.length; i++) {
    const c = rest[i];
    if (quote) {
      if (c === quote) quote = "";
      else cur += c;
    } else if (c === "'" || c === '"') {
      quote = c;
    } else if (/\s/.test(c)) {
      if (cur) { args.push(cur); cur = ""; }
    } else {
      cur += c;
    }
  }
  if (cur) args.push(cur);
  return { exe, args };
}

function readConfig(path) {
  try {
    const raw = JSON.parse(readFileSync(path, "utf8"));
    const hooks = raw && typeof raw.hooks === "object" && raw.hooks ? raw.hooks : raw;
    const out = {};
    for (const event of ["SessionStart", "UserPromptSubmit"]) {
      const groups = Array.isArray(hooks?.[event]) ? hooks[event] : [];
      const list = [];
      for (const group of groups) {
        const items = Array.isArray(group?.hooks) ? group.hooks : [];
        for (const hook of items) {
          if (!hook || (hook.type !== undefined && hook.type !== "command")) continue;
          if (typeof hook.command !== "string") continue;
          const parsed = parseCommand(hook.command);
          if (!parsed) continue;
          list.push({ ...parsed, timeoutMs: typeof hook.timeout === "number" ? hook.timeout * 1000 : DEFAULT_TIMEOUT_MS });
        }
      }
      out[event] = list;
    }
    return out;
  } catch {
    return { SessionStart: [], UserPromptSubmit: [] };
  }
}

function runCommand(spec, payload, cwd) {
  return new Promise((resolve) => {
    let child;
    try {
      child = spawn(spec.exe, spec.args, {
        cwd,
        env: { ...process.env, CLAUDE_PROJECT_DIR: cwd },
        windowsHide: true,
        stdio: ["pipe", "pipe", "pipe"],
      });
    } catch {
      resolve("");
      return;
    }
    let out = "";
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      resolve(out);
    };
    const timer = setTimeout(() => {
      try { child.kill(); } catch {}
      finish();
    }, spec.timeoutMs + 1000);
    child.stdout.on("data", (chunk) => {
      if (out.length < 2 * 1024 * 1024) out += chunk.toString("utf8");
    });
    child.stderr.on("data", () => {});
    child.on("error", finish);
    child.on("close", finish);
    try {
      child.stdin.on("error", () => {});
      child.stdin.end(JSON.stringify(payload) + "\n");
    } catch {
      finish();
    }
  });
}

async function runPoint(commands, payload, cwd, expectedEvent) {
  for (const spec of commands) {
    const text = await runCommand(spec, { ...payload, cwd }, cwd);
    const trimmed = text.trim();
    if (!trimmed.startsWith("{")) continue;
    try {
      const parsed = JSON.parse(trimmed);
      const hso = parsed?.hookSpecificOutput;
      if (hso && hso.hookEventName === expectedEvent && typeof hso.additionalContext === "string" && hso.additionalContext.trim()) {
        return hso.additionalContext;
      }
    } catch {}
  }
  return "";
}

function contextMessage(text) {
  return createUserMessage({
    content: [{ type: "text", text }],
    source: { kind: "mnemo-dsh-bridge", plugin: "mnemo" },
  });
}

function sessionIdOf(agent) {
  return agent?.session?.header?.id ?? agent?.session?.id ?? "";
}

function userPromptText(messages) {
  const parts = [];
  for (const message of messages || []) {
    if (message?.role && message.role !== "user") continue;
    const content = message?.content;
    if (typeof content === "string") { parts.push(content); continue; }
    if (!Array.isArray(content)) continue;
    for (const part of content) {
      if (typeof part === "string") parts.push(part);
      else if (part && part.type === "text" && typeof part.text === "string") parts.push(part.text);
    }
  }
  return parts.join("\n").trim();
}

export function apply(ctx, config = {}) {
  const configPath = config.configPath;
  if (!configPath) return;
  const hooks = readConfig(configPath);

  ctx.on("agent/created", async ({ agent, source, signal }) => {
    const commands = hooks.SessionStart || [];
    if (commands.length === 0) return;
    const cwd = agent?.session?.header?.cwd || process.cwd();
    try {
      const text = await runPoint(commands, {
        session_id: sessionIdOf(agent),
        transcript_path: "",
        hook_event_name: "SessionStart",
        source,
      }, cwd, "SessionStart");
      if (text && !signal?.aborted) agent.inject(contextMessage(text));
    } catch {}
  });

  ctx.on("agent/pre-step", async ({ agent, messages, turn, signal }, next) => {
    if (!messages || messages.length === 0) return next();
    let text = "";
    try {
      const cwd = agent?.session?.header?.cwd || process.cwd();
      text = await runPoint(hooks.UserPromptSubmit || [], {
        session_id: sessionIdOf(agent),
        transcript_path: "",
        hook_event_name: "UserPromptSubmit",
        prompt: userPromptText(messages),
      }, cwd, "UserPromptSubmit");
    } catch {}
    const downstream = await next();
    if (!text || signal?.aborted || !downstream || downstream.kind !== "enter") return downstream;
    return { ...downstream, messages: [...downstream.messages, contextMessage(text)] };
  });
}
