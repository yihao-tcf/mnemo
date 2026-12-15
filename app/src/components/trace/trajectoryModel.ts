// 轨迹的数据投影，结构对齐 DeepSeek Harness 的 Trajectory（TableRecord / TrajectoryCellProps）：
//   每轮先是「消息」组（用户输入、上下文），之后每次模型请求是「第 N 步」组：一条助手消息 + 它发起的工具调用。
//   每次模型请求有全会话递增的请求编号（请求 #N）。只做投影，不修改原始消息。
import type { ContentRef, MessageMeta, SessionMessage, TurnIndex } from "@/types";

export type CellKind = "user" | "context" | "compacted" | "message" | "tool" | "subtool";
export type RecordState = "completed" | "error" | "running";

export interface ToolCallRef {
  /** 工具调用所在记录的序号 */
  index: number;
  name: string;
  args: string;
}

export interface Cell {
  /** 全会话唯一的记录序号 */
  index: number;
  kind: CellKind;
  /** 列表里显示的一行：工具是「名称 · 参数」 */
  text: string;
  turn: number;
  /** 所属组：0 表示「消息」组，N 表示「第 N 步」 */
  step: number;
  startedAt: number | null;
  /** 秒；未知为 null */
  timeSeconds: number | null;
  isError?: boolean;
  /** 工具结果的一行预览（列表里 → 后面那段） */
  resultText?: string;
  /** 参数 / 用户输入 / 上下文正文 */
  inputDetail?: string;
  inputFull?: ContentRef;
  /** 工具结果 / 助手输出 */
  outputDetail?: string;
  outputFull?: ContentRef;
  thinkingDetail?: string;
  thinkingFull?: ContentRef;
  thinkingRedacted?: boolean;
  /** 助手消息发起的工具调用 */
  toolCalls?: ToolCallRef[];
  /** 工具调用所属的助手消息序号 */
  parentMessage?: number;
  toolName?: string;
  exitCode?: number;
  usage?: MessageMeta;
  model?: string;
  /** 助手消息对应的请求编号 */
  request?: number;
}

export interface TrajectoryRequest {
  number: number;
  turn: number;
  step: number;
  /** 助手消息的记录序号 */
  messageIndex: number;
  startedAt: number | null;
  completedAt: number | null;
  model?: string;
  usage?: MessageMeta;
  toolCalls: number;
  status: RecordState;
}

export interface TrajectoryTurn {
  turn: number;
  cells: Cell[];
}

export interface TrajectoryModel {
  turns: TrajectoryTurn[];
  requests: TrajectoryRequest[];
  cells: Cell[];
}

const oneLine = (text: string, max = 400) => {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > max ? line.slice(0, max) + "…" : line;
};

const textOf = (message: SessionMessage) =>
  message.blocks?.length
    ? message.blocks
        .filter((b) => b.type === "text")
        .map((b) => (b as { text: string }).text)
        .join("\n\n")
    : (message.content ?? "");

export function buildTrajectory(messages: SessionMessage[], index: TurnIndex[]): TrajectoryModel {
  const ranges =
    index.length > 0
      ? index
      : messages.length
        ? [{ turnId: "t1", firstMessageIndex: 0, lastMessageIndex: messages.length - 1 } as TurnIndex]
        : [];
  const cells: Cell[] = [];
  const requests: TrajectoryRequest[] = [];
  const turns: TrajectoryTurn[] = [];

  ranges.forEach((range, ti) => {
    const turnNo = ti + 1;
    const turn: TrajectoryTurn = { turn: turnNo, cells: [] };
    const calls = new Map<string, Cell>();
    let step = 0;
    let prevTs: number | null = null;
    const push = (cell: Omit<Cell, "index" | "turn">) => {
      const full = { ...cell, index: cells.length, turn: turnNo } as Cell;
      cells.push(full);
      turn.cells.push(full);
      return full;
    };

    for (let mi = range.firstMessageIndex; mi <= range.lastMessageIndex && mi < messages.length; mi++) {
      const message = messages[mi];
      const ts = message.ts ?? null;

      if (message.injected || message.role === "system") {
        const text = textOf(message);
        if (text.trim())
          push({ kind: "context", text: oneLine(text), step, startedAt: ts, timeSeconds: 0, inputDetail: text });
        if (ts !== null) prevTs = ts;
        continue;
      }

      const blocks = message.blocks?.length ? message.blocks : textOf(message) ? [{ type: "text" as const, text: textOf(message) }] : [];

      if (message.role === "assistant" && blocks.some((b) => b.type !== "tool_result")) {
        // 一次模型请求 = 一条助手消息（合并思考、正文）+ 之后的工具调用
        step += 1;
        const text = blocks
          .filter((b) => b.type === "text")
          .map((b) => (b as { text: string }).text)
          .join("\n\n");
        const thinking = blocks.filter((b) => b.type === "thinking") as Extract<(typeof blocks)[number], { type: "thinking" }>[];
        const thinkingText = thinking.map((b) => b.text || b.summary || "").filter(Boolean).join("\n\n");
        const start = prevTs ?? ts;
        const request = requests.length + 1;
        const msg = push({
          kind: "message",
          text: oneLine(text || thinkingText),
          step,
          startedAt: start,
          timeSeconds: start !== null && ts !== null && ts >= start ? (ts - start) / 1000 : null,
          outputDetail: text || undefined,
          outputFull: (blocks.find((b) => b.type === "text") as { full?: ContentRef } | undefined)?.full,
          thinkingDetail: thinkingText || undefined,
          thinkingFull: thinking.length === 1 ? thinking[0].full : undefined,
          thinkingRedacted: thinking.length > 0 && thinking.every((b) => b.redacted && !b.text),
          toolCalls: [],
          usage: message.meta,
          model: message.meta?.model,
          request,
        });
        requests.push({
          number: request,
          turn: turnNo,
          step,
          messageIndex: msg.index,
          startedAt: start,
          completedAt: ts,
          model: message.meta?.model,
          usage: message.meta,
          toolCalls: 0,
          status: "completed",
        });
        for (const block of blocks) {
          if (block.type !== "tool_call") continue;
          const args = block.title || block.detail || "";
          const tool = push({
            kind: "tool",
            text: args ? `${block.rawName} · ${oneLine(args, 300)}` : block.rawName,
            step,
            startedAt: ts,
            timeSeconds: null,
            inputDetail: block.inputPreview,
            inputFull: block.inputFull,
            parentMessage: msg.index,
            toolName: block.rawName,
          });
          msg.toolCalls!.push({ index: tool.index, name: block.rawName, args });
          requests[requests.length - 1].toolCalls += 1;
          calls.set(block.id, tool);
        }
        if (ts !== null) prevTs = ts;
        // 同一条消息里也可能带结果（少见），交给下面统一处理
      } else if (message.role !== "assistant") {
        const text = blocks
          .filter((b) => b.type === "text")
          .map((b) => (b as { text: string }).text)
          .join("\n\n");
        if (text.trim() && message.role === "user")
          push({ kind: "user", text: oneLine(text), step, startedAt: ts, timeSeconds: 0, inputDetail: text, inputFull: (blocks.find((b) => b.type === "text") as { full?: ContentRef } | undefined)?.full });
      }

      for (const block of blocks) {
        if (block.type === "tool_result") {
          let tool = block.callId ? calls.get(block.callId) : undefined;
          if (!tool) tool = push({ kind: "tool", text: "tool output", step, startedAt: ts, timeSeconds: null });
          tool.outputDetail = block.preview;
          tool.outputFull = block.full;
          tool.resultText = oneLine(block.preview.split("\n").find((l) => l.trim()) ?? "", 300);
          tool.exitCode = block.exitCode;
          tool.isError = block.status === "error" || block.status === "interrupted";
          if (block.durationMs !== undefined) tool.timeSeconds = block.durationMs / 1000;
          else if (tool.startedAt !== null && ts !== null && ts >= tool.startedAt) tool.timeSeconds = (ts - tool.startedAt) / 1000;
          if (tool.isError && tool.parentMessage !== undefined) {
            const req = requests.find((r) => r.messageIndex === tool!.parentMessage);
            if (req) req.status = "error";
          }
        } else if (block.type === "event") {
          if (block.kind === "compaction")
            push({ kind: "compacted", text: oneLine(block.text ?? ""), step, startedAt: ts, timeSeconds: 0, outputDetail: block.text, outputFull: block.full });
          else if (block.text)
            push({ kind: "context", text: oneLine(block.text), step, startedAt: ts, timeSeconds: 0, inputDetail: block.text, inputFull: block.full });
        }
      }
      if (ts !== null) prevTs = Math.max(prevTs ?? ts, ts);
    }
    // 没有结果的工具调用：仍在等待
    for (const cell of turn.cells) {
      if (cell.kind === "tool" && cell.outputDetail === undefined && cell.timeSeconds === null) cell.timeSeconds = null;
    }
    if (turn.cells.length) turns.push(turn);
  });

  return { turns, requests, cells };
}

export const stateOf = (cell: Cell): RecordState =>
  cell.isError ? "error" : cell.kind === "tool" && cell.outputDetail === undefined ? "running" : "completed";
