import {
  Search,
  PanelLeft,
  PanelRight,
  SquarePen,
  MessageSquare,
  SlidersHorizontal,
  KeyRound,
  ChartNoAxesCombined,
  ArrowLeft,
  Moon,
  Sun,
} from "lucide-react";
import { useState, useEffect, useRef } from "react";
import { createRoot } from "react-dom/client";
import "../styles.css";
import {
  api,
  headers,
  authenticate,
  empty,
  type Snapshot,
  type Probe,
  type EventRow,
} from "./api";
import { WarRoom } from "./WarRoom";
import { Gateway } from "./Gateway";
import { Switchboard } from "./Switchboard";
import { CommandPalette } from "./CommandPalette";
function Brand({ dark, home }: { dark: boolean; home: () => void }) {
  return (
    <a
      href="/"
      className="brand"
      onClick={(e) => {
        e.preventDefault();
        home();
      }}
    >
      <img
        width="156"
        src={"/brand/" + (dark ? "lockup-dark" : "lockup-light") + ".svg"}
        alt="LibraPort · 枢衡"
      />
    </a>
  );
}
function useConsole() {
  const [en, lang] = useState(localStorage.lang === "en-US");
  const [dark, theme] = useState(localStorage.theme !== "light");
  const t = (cn: string, us: string) => (en ? us : cn);
  const [locked, lock] = useState(false);
  const [clock, tick] = useState(Date.now());
  const [route, path] = useState(location.pathname);
  const first = useRef(true);
  useEffect(() => {
    const needToken = () => lock(true);
    window.addEventListener("auth-required", needToken);
    const timer = setInterval(() => tick(Date.now()), 1000);
    return () => {
      clearInterval(timer);
      window.removeEventListener("auth-required", needToken);
    };
  }, []);
  const [tab, pane] = useState(1);
  const [snap, update] = useState(empty);
  const [thread, select] = useState(
    location.pathname.match(/^\/threads\/([a-zA-Z0-9_-]+)$/)?.[1] || "",
  );
  const [events, show] = useState<EventRow[]>([]);
  const [goal, draft] = useState("");
  const [notes, setNotes] = useState<Record<string, string>>({});
  const note = notes[thread] ?? "";
  const edit = (change: React.SetStateAction<string>) => {
    setNotes((previous) => ({
      ...previous,
      [thread]:
        typeof change === "function" ? change(previous[thread] ?? "") : change,
    }));
  };
  const [workspace, folder] = useState("");
  const [writer, assign] = useState("Executor");
  const [reply, output] = useState("Auto");
  const [notice, notify] = useState("");
  const [probes, report] = useState<Probe[]>([]);
  const [secret, reveal] = useState("");
  const [kind, type] = useState("openai");
  const [preset, fill] = useState<string[]>([]);
  const [isolate, setIsolate] = useState(false);
  const [alias, nameAlias] = useState("");
  const [routeChain, setChain] = useState<string[]>([]);
  const palette = useRef<HTMLDialogElement>(null);
  const [query, search] = useState("");
  useEffect(() => {
    const toggle = (e: KeyboardEvent) => {
      if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "k" &&
        palette.current
      ) {
        e.preventDefault();
        search("");
        if (palette.current.open) palette.current.close();
        else palette.current.showModal();
      }
    };
    window.addEventListener("keydown", toggle);
    return () => window.removeEventListener("keydown", toggle);
  }, []);
  const [chain, bind] = useState<string[]>([]);
  const [seat, role] = useState("Judge");
  const [undo, pending] = useState<{
    op: string;
    id: string;
    until: number;
    label: string;
  }>();
  const [seconds, count] = useState(15);
  const [busy, probing] = useState(false);
  const timeline = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const links = [
    ["/", t("作战室", "War room")],
    ["/switchboard", t("就绪度与连接", "Connections")],
    ["/gateway", t("密钥与账本", "Gateway")],
    ["/keys", t("虚拟密钥", "Virtual keys")],
    ["/ledger", t("请求账本", "Ledger")],
  ];
  const go = (s: string) => {
    if (location.pathname !== s) history.pushState({}, "", s);
    if (s === "/") select("");
    path(s);
    pane(1);
  };
  useEffect(() => {
    document.documentElement.classList.toggle("dark", dark);
    localStorage.theme = dark ? "dark" : "light";
    document.documentElement.lang = localStorage.lang = en ? "en-US" : "zh-CN";
  }, [dark, en]);
  useEffect(() => {
    const pop = () => {
      path(location.pathname);
      select(location.pathname.split("/threads/")[1] || "");
      pane(1);
    };
    window.addEventListener("popstate", pop);
    return () => window.removeEventListener("popstate", pop);
  }, []);
  const fail = () =>
    notify(
      t(
        "操作未完成，请检查工作区、模型名称和通道就绪度。",
        "Check workspace, model and channel readiness.",
      ),
    );
  const refresh = () =>
    api<Snapshot>("state")
      .then((data) => {
        update(data);
        if (
          first.current &&
          location.pathname === "/" &&
          !data.channels.length
        ) {
          history.replaceState({}, "", "/switchboard");
          path("/switchboard");
        }
        first.current = false;
      })
      .catch(fail);
  useEffect(() => {
    if (locked) return;
    refresh();
    const timer = setInterval(refresh, 2200);
    return () => clearInterval(timer);
  }, [en, locked]);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => notify(""), 5500);
    return () => clearTimeout(timer);
  }, [notice]);
  useEffect(() => {
    follow.current = true;
    show([]);
    if (!thread || locked) return;
    const receive = (data: string) => {
      const rows: EventRow[] = JSON.parse(data);
      if (rows.some((row) => row.kind === "phase")) refresh();
      show((previous) => {
        const result = previous.filter((row) => row.seq < rows[0].seq);
        for (const row of rows) {
          const last = result.at(-1);
          if (
            row.kind === "delta" &&
            last?.kind === "delta" &&
            row.role === last.role &&
            row.text.startsWith(last.text)
          )
            result.pop();
          result.push(row);
        }
        return result.slice(-256);
      });
    };
    const controller = new AbortController();
    const { signal } = controller;
    async function connect() {
      try {
        const response = await fetch("/api/admin/events/" + thread, {
          headers: headers(),
          signal,
        });
        if (response.status === 403) {
          lock(true);
          return;
        }
        if (!response.ok || !response.body) throw Error("events");
        const reader = response.body
          .pipeThrough(new TextDecoderStream())
          .getReader();
        let buffer = "";
        while (!signal.aborted) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += value;
          const lines = buffer.split("\n");
          buffer = lines.pop() || "";
          for (const line of lines)
            if (line.startsWith("data:")) receive(line.slice(5));
        }
      } catch {
        if (!signal.aborted) fail();
      }
      if (!signal.aborted)
        setTimeout(() => {
          if (!signal.aborted) connect();
        }, 1500);
    }
    connect();
    return () => controller.abort();
  }, [thread, locked]);
  useEffect(() => {
    if (follow.current && timeline.current)
      timeline.current.scrollTop = timeline.current.scrollHeight;
  }, [events]);
  useEffect(() => {
    if (!undo) return;
    const timer = setInterval(() => {
      const left = Math.ceil((undo.until - Date.now()) / 1000);
      count(left);
      if (left <= 0) {
        clearInterval(timer);
        pending(undefined);
        api(undo.op, { id: undo.id })
          .then(() => {
            if (undo.op === "clear") {
              select("");
              go("/");
            }
            if (undo.op === "revoke") reveal("");
            refresh();
          })
          .catch(fail);
      }
    }, 200);
    return () => clearInterval(timer);
  }, [undo]);
  const remove = (op: string, id: string, label: string) => {
    if (undo) {
      notify(
        t(
          "请先撤销或等待当前操作完成",
          "Wait for the pending action or undo it",
        ),
      );
      return;
    }
    count(15);
    pending({ op, id, label, until: Date.now() + 15000 });
  };
  const copy = (s: string) =>
    navigator.clipboard
      .writeText(s)
      .then(() => notify(t("已复制", "Copied")))
      .catch(fail);
  const current = snap.threads.find((r) => r.thread === thread);
  const active =
    thread && !["Done", "NeedsHuman"].includes(current?.state || "");
  const chosen = (s: string) =>
    snap.roles.find((r) => r.role === s)?.chain || [];
  const setup = () => {
    go("/switchboard");
    notify(
      t(
        "请探测通道并绑定所需席位，裁判需要 API。",
        "Probe and bind the required seats. Judge needs an API.",
      ),
    );
  };
  const probe = async () => {
    probing(true);
    try {
      report(await api<Probe[]>("probe"));
    } catch {
      fail();
    } finally {
      probing(false);
    }
  };
  const status = (text: string, ok = true) => (
    <span className={ok ? "tag" : "tag warn"}>{text}</span>
  );
  return {
    locked,
    lock,
    dark,
    lang,
    theme,
    notice,
    undo,
    pending,
    en,
    t,
    clock,
    route,
    tab,
    pane,
    snap,
    thread,
    select,
    events,
    goal,
    draft,
    note,
    edit,
    workspace,
    folder,
    writer,
    assign,
    reply,
    output,
    notify,
    kind,
    type,
    isolate,
    setIsolate,
    seat,
    role,
    timeline,
    follow,
    links,
    go,
    fail,
    refresh,
    remove,
    current,
    active,
    chosen,
    setup,
    status,
    path,
    probes,
    preset,
    fill,
    alias,
    nameAlias,
    routeChain,
    setChain,
    chain,
    bind,
    seconds,
    busy,
    copy,
    probe,
    secret,
    reveal,
    palette,
    query,
    search,
  };
}
export type ConsoleState = ReturnType<typeof useConsole>;
function App() {
  const state = useConsole();
  const [collapsed, collapse] = useState(false);
  const {
    notify,
    locked,
    lock,
    go,
    dark,
    en,
    lang,
    theme,
    t,
    route,
    links,
    notice,
    undo,
    pending,
    seconds,
    thread,
  } = state;
  const inRoom = route === "/" || route.startsWith("/threads/");
  const heading = links.find(([p]) => p === route)?.[1] || links[1][1];
  const back = thread ? "/threads/" + thread : "/";
  if (locked)
    return (
      <main className="page">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            authenticate(String(new FormData(e.currentTarget).get("token")));
            lock(false);
            notify("");
          }}
        >
          <label>
            {t("管理员令牌", "Admin token")}
            <input name="token" type="password" required autoFocus />
          </label>
          <button>{t("连接", "Connect")}</button>
        </form>
      </main>
    );
  return (
    <>
      <CommandPalette {...state} />{" "}
      <div
        className={
          "workspace pane-" + state.tab + (collapsed ? " collapsed" : "")
        }
      >
        <aside className="rail">
          <div className="row">
            <Brand dark={dark} home={() => go("/")} />
            <button
              aria-label={t("搜索", "Search")}
              title="Ctrl + K"
              onClick={() => {
                state.search("");
                state.palette.current?.showModal();
              }}
            >
              <Search />
            </button>
          </div>
          <nav>
            {inRoom ? (
              <button className="selected" onClick={() => go(back)}>
                <MessageSquare />
                {links[0][1]}
              </button>
            ) : (
              <button onClick={() => go(back)}>
                <ArrowLeft />
                {t("返回作战室", "Back to room")}
              </button>
            )}
            <h3>{t("工作区", "Workspace")}</h3>
            {links.slice(1).map(([path, label]) => {
              if (path === "/gateway") return null;
              const Icon =
                path === "/switchboard"
                  ? SlidersHorizontal
                  : path === "/keys"
                    ? KeyRound
                    : ChartNoAxesCombined;
              return (
                <button
                  key={path}
                  className={
                    route === path ||
                    (route === "/connect" && path === "/switchboard") ||
                    (route === "/gateway" && path === "/ledger")
                      ? "selected"
                      : ""
                  }
                  onClick={() => go(path)}
                >
                  <Icon />
                  {label}
                </button>
              );
            })}
          </nav>
          <h3>
            {t("最近会话", "Recent threads")} · {state.snap.threads.length}
          </h3>
          <div className="history">
            {[...state.snap.threads]
              .sort((a, b) => b.updated - a.updated)
              .map((r) => (
                <button
                  key={r.thread}
                  title={r.state + " · " + r.thread}
                  className={inRoom && thread === r.thread ? "selected" : ""}
                  onClick={() => {
                    state.select(r.thread);
                    go("/threads/" + r.thread);
                  }}
                >
                  <i data-state={r.state} />
                  <span>{r.title || "#" + r.thread.slice(0, 7)}</span>
                </button>
              ))}
          </div>
          <button className="new" onClick={() => go("/")}>
            <SquarePen />
            {t("新任务", "New task")}
          </button>
        </aside>
        <div className="desk">
          <header>
            <button
              aria-label={t("侧边栏", "Sidebar")}
              onClick={() =>
                matchMedia("(max-width: 800px)").matches
                  ? state.pane(0)
                  : collapse(!collapsed)
              }
            >
              <PanelLeft />
            </button>
            <span className="crumb">
              {inRoom ? links[0][1] : t("设置", "Settings")}
            </span>{" "}
            /
            <span className="trail">
              {inRoom
                ? state.current?.title ||
                  (thread ? "#" + thread.slice(0, 7) : t("新任务", "New task"))
                : heading}
            </span>
            <button onClick={() => lang(!en)}>{en ? "中文" : "EN"}</button>
            <button
              aria-label={dark ? t("浅色", "Light") : t("深色", "Dark")}
              onClick={() => theme(!dark)}
            >
              {dark ? <Sun /> : <Moon />}
            </button>
            {inRoom && (
              <button
                aria-label={t("席位", "Seats")}
                onClick={() => state.pane(state.tab === 2 ? 1 : 2)}
              >
                <PanelRight />
              </button>
            )}
          </header>
          {inRoom ? (
            <WarRoom {...state} />
          ) : (
            <main className="page" key={route}>
              <div>
                <h1>{heading}</h1>
                {["/switchboard", "/connect"].includes(route) ? (
                  <Switchboard {...state} />
                ) : (
                  <Gateway {...state} />
                )}
              </div>
            </main>
          )}
        </div>
        {state.tab !== 1 && (
          <button
            className="shade"
            aria-label={t("关闭", "Close")}
            onClick={() => state.pane(1)}
          />
        )}
      </div>
      {(notice || undo) && (
        <div className="toast" role="status">
          {notice}
          {undo && (
            <div>
              {undo.label} · {undo.id.slice(0, 10)}{" "}
              <button onClick={() => pending(undefined)}>
                {t("撤销", "Undo")} {seconds}s
              </button>
            </div>
          )}
        </div>
      )}
    </>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
