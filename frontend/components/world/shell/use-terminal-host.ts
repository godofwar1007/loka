"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { isDesktopApp } from "@/lib/desktop";
import { orgStorageKey } from "@/lib/org-storage";
import { layoutKey, loadLayout, publishTerminals, runningTerminals, savedSummaries, terminalSummaries, watchTerminals } from "@/lib/terminal-layout";
import type { TypedReport } from "@/lib/terminal-type";
import { sendQuote, type MessageQuote } from "../quote";
import type { TerminalCloser, TerminalCommand, TerminalReader, TerminalRequest } from "../terminal";
import { NO_TERMINAL_SUMMARIES, QUOTE_KEEP_MS } from "./types";
export function useTerminalHost(meId: string | null, orgId?: string | null) {
  const terminalList = useSyncExternalStore(watchTerminals, terminalSummaries, () => NO_TERMINAL_SUMMARIES);
  const terminalsRunning = runningTerminals(terminalList);
  const terminalCount = terminalList.reduce((n, t) => n + t.panes, 0);
  const [terminalCommand, setTerminalCommand] = useState<TerminalCommand | null>(null);

  useEffect(() => {
    void import("../terminal").then((m) => m.releaseEmbedTerminals("dock", new Set()));
  }, []);

  useEffect(() => {
    const saved = loadLayout(window.localStorage, layoutKey(meId, orgId));
    if (!saved || !isDesktopApp() || !Object.values(saved.panes).some((pane) => pane.native)) return;
    let gone = false;
    void import("../workbench/bridge")
      .then(({ wb }) => wb.homeTermList())
      .then((live) => {
        if (!gone && !terminalSummaries().length) publishTerminals(savedSummaries(saved, live));
      })
      .catch(() => {});
    return () => {
      gone = true;
    };
  }, [meId, orgId]);

  const [terminalRequest, setTerminalRequest] = useState<TerminalRequest | null>(null);
  const [terminalTalk, setTerminalTalk] = useState<string | null>(null);
  const terminalQuote = useRef<{ id: number; writer: string; quote: MessageQuote } | null>(null);
  const onTerminalTyped = useCallback((id: number, report: TypedReport | null) => {
    setTerminalRequest((asked) => (asked?.id === id ? null : asked));
    const pending = terminalQuote.current;
    if (pending?.id !== id) return;
    terminalQuote.current = null;
    if (!report) return;
    setTerminalTalk(pending.writer);
    const deliver = (quote: MessageQuote) => sendQuote(`agent:${pending.writer}`, quote, QUOTE_KEEP_MS);
    if (!report.ran) {
      deliver({ ...pending.quote, context: report.context });
      return;
    }
    void report.ran.then((output) =>
      deliver(
        output
          ? { ...pending.quote, text: output, label: `Ran in the terminal on ${report.device}`, context: `The person ran this in the terminal on ${report.device}. The quote is the command line and its output.` }
          : { ...pending.quote, context: report.context },
      ),
    );
  }, []);

  const terminalReader = useRef<TerminalReader | null>(null);
  const terminalCloser = useRef<TerminalCloser | null>(null);
  const terminalHolder = useRef<HTMLDivElement>(null);
  const [terminalNode, setTerminalNode] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const node = document.createElement("div");
    node.className = "flex h-full min-h-0 w-full";
    terminalHolder.current?.appendChild(node);
    setTerminalNode(node);
    return () => node.remove();
  }, []);

  return useMemo(
    () => ({
      terminalList,
      terminalsRunning,
      terminalCount,
      terminalCommand,
      setTerminalCommand,
      terminalRequest,
      setTerminalRequest,
      terminalTalk,
      setTerminalTalk,
      terminalQuote,
      onTerminalTyped,
      terminalReader,
      terminalCloser,
      terminalHolder,
      terminalNode,
    }),
    [
      terminalList,
      terminalsRunning,
      terminalCount,
      terminalCommand,
      terminalRequest,
      terminalTalk,
      onTerminalTyped,
      terminalNode,
    ],
  );
}

export function useChatMemory(meId: string | null, orgId?: string | null) {
  const sideKey = meId ? orgStorageKey("world.side-agent", meId, orgId) : null;
  const [sideId, setSideId] = useState<string | null>(null);
  const rememberSide = useCallback(
    (id: string | null) => {
      setSideId(id);
      if (!sideKey) return;
      try {
        window.localStorage.setItem(sideKey, JSON.stringify({ id, v: 2 }));
      } catch {}
    },
    [sideKey],
  );
  useEffect(() => {
    if (!sideKey) {
      setSideId(null);
      return;
    }
    try {
      const saved = JSON.parse(window.localStorage.getItem(sideKey) ?? "null") as { id?: unknown } | null;
      setSideId(saved && typeof saved.id === "string" ? saved.id : null);
    } catch {
      setSideId(null);
    }
  }, [sideKey]);
  const sideRef = useRef(sideId);
  sideRef.current = sideId;

  const [chatLast, setChatLast] = useState<{ agentId: string | null; channelId: string | null }>({ agentId: null, channelId: null });
  const chatLastKey = meId ? orgStorageKey("world.chatLast", meId, orgId) : null;
  useEffect(() => {
    if (!chatLastKey) {
      setChatLast({ agentId: null, channelId: null });
      return;
    }
    try {
      const saved = JSON.parse(window.localStorage.getItem(chatLastKey) ?? "null") as { agentId?: unknown; channelId?: unknown } | null;
      setChatLast({
        agentId: typeof saved?.agentId === "string" ? saved.agentId : null,
        channelId: typeof saved?.channelId === "string" ? saved.channelId : null,
      });
    } catch {
      setChatLast({ agentId: null, channelId: null });
    }
  }, [chatLastKey]);
  const rememberChat = useCallback(
    (selection: { agentId: string | null; channelId: string | null }) => {
      setChatLast(selection);
      if (!chatLastKey) return;
      try {
        window.localStorage.setItem(chatLastKey, JSON.stringify(selection));
      } catch {}
    },
    [chatLastKey],
  );

  const recentTalkKey = meId ? orgStorageKey("world.recentTalk", meId, orgId) : null;
  const recentAgents = useRef<string[]>([]);
  useEffect(() => {
    if (!recentTalkKey) {
      recentAgents.current = [];
      return;
    }
    try {
      const saved = JSON.parse(window.localStorage.getItem(recentTalkKey) ?? "[]");
      recentAgents.current = Array.isArray(saved) ? saved.filter((id): id is string => typeof id === "string").slice(0, 6) : [];
    } catch {
      recentAgents.current = [];
    }
  }, [recentTalkKey]);
  const rememberRecentAgent = useCallback(
    (id: string) => {
      recentAgents.current = [id, ...recentAgents.current.filter((entry) => entry !== id)].slice(0, 6);
      if (!recentTalkKey) return;
      try {
        window.localStorage.setItem(recentTalkKey, JSON.stringify(recentAgents.current));
      } catch {}
    },
    [recentTalkKey],
  );

  return {
    sideId,
    rememberSide,
    sideRef,
    chatLast,
    rememberChat,
    recentAgents,
    rememberRecentAgent,
  };
}
