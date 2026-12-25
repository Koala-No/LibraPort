import { useState, useEffect, useRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";
const roles = ["Judge", "Planner", "Executor", "Specialist"];
const labels = ["裁判", "决策", "执行", "会诊"];
const defaults = ["API", "Gemini", "Codex", "Claude"];
type Channel = {
  name: string;
  kind: string;
  url: string;
  model: string;
  price: number;
};
type Snapshot = {
  aliases: { name: string; chain: string[] }[];
  samples: {
    id: number;
    keyid: string;
    expires: number;
    prompt: string;
    truncated: boolean;
  }[];
  cooldowns: Record<string, number>;
  channels: Channel[];
  roles: { role: string; chain: string[] }[];
  keys: {
    id: string;
    consumer: string;
    models: string[];
    rpm: number;
    daily: number;
    remaining: number;
    expires: number;
  }[];
  threads: {
    thread: string;
    state: string;
    isolated: boolean;
    hops: number;
    max_hops: number;
    started: number;
    updated: number;
    cost: number;
  }[];
  leases: { writer: string; thread: string }[];
  ledger: {
    channel: string;
    status: number;
    ttft: number;
    ms: number;
    cost: number;
    hops: number;
    usage: unknown;
    consumer?: string;
    tpot: number;
    attempts?: { name: string; ms: number; status: number }[];
  }[];
  binary: string;
  workspace: string;
};
type EventRow = { role: string; kind: string; text: string; seq: number };
type Probe = { name: string; ok: boolean; path?: string };
const empty: Snapshot = {
  cooldowns: {},
  channels: [],
  roles: [],
  keys: [],
  threads: [],
  leases: [],
  ledger: [],
  aliases: [],
  samples: [],
  binary: "",
  workspace: "",
};
let token = "";
function headers(): Record<string, string> {
  return {
    "x-libraport": "console",
    ...(token ? { Authorization: "Bearer " + token } : {}),
  };
}
async function api<T = unknown>(op: string, data: unknown = {}): Promise<T> {
  const r = await fetch("/api/admin/" + op, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers() },
    body: JSON.stringify(data),
  });
  if (r.status === 403) window.dispatchEvent(new Event("auth-required"));
  if (!r.ok) throw Error(op);
  return r.json();
}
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
function Picker({
  value,
  choices,
  onChange,
  label,
}: {
  value: string;
  choices: string[];
  onChange: (s: string) => void;
  label: string;
}) {
  const [open, set] = useState(false);
  const [q, search] = useState("");
  return (
    <div
      className="picker"
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) set(false);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") set(false);
      }}
    >
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          set(!open);
          search("");
        }}
      >
        {value || label} <span>⌄</span>
      </button>
      {open && (
        <div className="menu">
          {choices.length > 5 && (
            <input
              autoFocus
              aria-label={label}
              value={q}
              onChange={(e) => search(e.target.value)}
            />
          )}{" "}
          {choices
            .filter((s) => s.toLowerCase().includes(q.toLowerCase()))
            .map((s) => (
              <button
                type="button"
                key={s}
                onClick={() => {
                  onChange(s);
                  set(false);
                }}
              >
                {s}
              </button>
            ))}
        </div>
      )}
    </div>
  );
}
const presets = [
  ["OpenAI", "https://api.openai.com/v1", "gpt-4o-mini"],
  ["Anthropic", "https://api.anthropic.com/v1", "claude-sonnet-4-6"],
  [
    "Google Gemini",
    "https://generativelanguage.googleapis.com/v1beta/openai",
    "gemini-2.5-flash",
  ],
  ["DeepSeek", "https://api.deepseek.com/v1", "deepseek-chat"],
  [
    "DashScope / 百炼",
    "https://dashscope.aliyuncs.com/compatible-mode/v1",
    "qwen-plus",
  ],
  ["Volcengine Ark", "https://ark.cn-beijing.volces.com/api/v3", "ep-"],
  ["智谱 GLM", "https://open.bigmodel.cn/api/paas/v4", "glm-4-flash"],
  ["Moonshot Kimi", "https://api.moonshot.cn/v1", "moonshot-v1-8k"],
  ["OpenRouter", "https://openrouter.ai/api/v1", "openai/gpt-4o-mini"],
  ["Local Ollama", "http://127.0.0.1:11434/v1", "llama3.2"],
];
function Card({ event, en }: { event: EventRow; en: boolean }) {
  let fields: Record<string, unknown> = {};
  try {
    const parsed = JSON.parse(event.text.replace(/^```(?:json)?|```$/g, ""));
    if (parsed && typeof parsed === "object") fields = parsed;
  } catch {
    /* Recovered events and plain text briefs have no JSON body. */
  }
  const title =
    event.kind === "diff"
      ? "Git diff"
      : fields.specific_question || fields.question
        ? "ConsultationBrief"
        : "ExecutionBrief";
  return (
    <details className="brief">
      <summary>
        {event.kind === "diff"
          ? en
            ? "Changes"
            : "工作树差异"
          : en
            ? "Handoff brief"
            : "交接单"}{" "}
        · {title}
      </summary>
      {Object.keys(fields).length
        ? Object.entries(fields).map(([key, value]) => (
            <div key={key}>
              <strong>{key}</strong>
              <pre>
                {Array.isArray(value)
                  ? value
                      .map((v) =>
                        typeof v === "string" ? v : JSON.stringify(v),
                      )
                      .join("\n")
                  : typeof value === "string"
                    ? value
                    : JSON.stringify(value, null, 2)}
              </pre>
            </div>
          ))
        : event.text}
    </details>
  );
}
function App() {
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
  const [note, edit] = useState("");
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
  ];
  const go = (s: string) => {
    if (location.pathname !== s) history.pushState({}, "", s);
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
  const send = async () => {
    if (!chosen("Judge").length) return setup();
    if (!goal.trim()) return notify(t("请填写任务目标", "Enter a task"));
    try {
      const r = await api<{ thread: string }>("dispatch_task", {
        text: goal + (reply === "Auto" ? "" : "\nReply in " + reply),
        workspace,
        isolate,
        writer,
      });
      select(r.thread);
      go("/threads/" + r.thread);
      draft((old) => (old === goal ? "" : old));
      pane(1);
      refresh();
    } catch {
      fail();
    }
  };
  const post = (action: string, w?: string) => {
    if (action === "post") {
      const mention = note.trimStart().split(/\s+/)[0];
      const target = roles.find(
        (role) => mention.toLowerCase() === "@" + role.toLowerCase(),
      );
      if (target && !chosen(target).length) return setup();
      if (target === "Specialist") action = "consult";
    }
    if (!thread)
      return notify(t("请先发起或选择任务", "Start or select a task"));
    if (
      (w && !chosen(w).length) ||
      (action === "consult" && !chosen("Specialist").length)
    )
      return setup();
    api("thread_post", {
      thread,
      action,
      writer: w,
      text: action === "post" || action === "consult" ? note : "",
    })
      .then(() => {
        if (action === "post" || action === "consult")
          edit((old) => (old === note ? "" : old));
        refresh();
      })
      .catch(fail);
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
  const nav = (
    <>
      {links.map(([p, label]) => (
        <button
          key={p}
          className={route === p ? "selected" : ""}
          onClick={() => go(p)}
        >
          {label}
        </button>
      ))}
    </>
  );
  const side = (
    <aside className={"left " + (tab === 0 ? "visible" : "")}>
      <nav>{nav}</nav>
      <hr />
      <div className="row">
        <h3>{t("共享会话", "Threads")}</h3>
        <button
          onClick={() => {
            {
              select("");
              go("/");
            }
            pane(1);
          }}
        >
          {t("新任务", "New task")}
        </button>
      </div>
      {!snap.threads.length && (
        <p>
          {t(
            "发起任务后，可在这里切换会话。",
            "Start a task to open a thread.",
          )}
        </p>
      )}
      {[...snap.threads].reverse().map((r) => (
        <button
          key={r.thread}
          className={"thread " + (thread === r.thread ? "selected" : "")}
          onClick={() => {
            select(r.thread);
            go("/threads/" + r.thread);
            pane(1);
          }}
        >
          <span>#{r.thread.slice(0, 7)}</span>
          {status(r.state, r.state !== "NeedsHuman")}
        </button>
      ))}
    </aside>
  );
  const seats = (
    <aside className={"right " + (tab === 2 ? "visible" : "")}>
      <div className="row">
        <h2>{t("协作席位", "Role seats")}</h2>
        <button onClick={() => go("/switchboard")}>
          {t("配置", "Set up")}
        </button>
      </div>
      {roles.map((r, i) => (
        <section key={r} data-seat={r}>
          <div className="row">
            <strong>{en ? r : labels[i] + " · " + r}</strong>
            {status(
              chosen(r).length ? t("已绑定", "Bound") : t("待配置", "Set up"),
              !!chosen(r).length,
            )}
          </div>
          <p>{chosen(r).join(" → ") || defaults[i]}</p>
          {i >= 2 && (
            <button onClick={() => (active ? post("transfer", r) : assign(r))}>
              {active
                ? t("移交写锁", "Transfer lease")
                : writer === r
                  ? t("主刀席位", "Lead")
                  : t("设为主刀", "Make lead")}
            </button>
          )}
        </section>
      ))}
      <h3>{t("工作区写锁", "Write lease")}</h3>
      <p>
        {snap.leases.find((l) => l.thread === thread)?.writer ||
          t("空闲", "Available")}
      </p>
    </aside>
  );
  const composer = (
    <div className="compose">
      <textarea
        aria-label={t("任务目标", "Task")}
        placeholder={t(
          "描述任务、约束和验收条件…",
          "Describe the task and acceptance criteria…",
        )}
        value={goal}
        onChange={(e) => draft(e.target.value)}
        onKeyDown={(e) => {
          if (e.ctrlKey && e.key === "Enter") send();
        }}
      />
      <input
        aria-label="Workspace"
        placeholder={workspace || snap.workspace || "Workspace"}
        value={workspace}
        onChange={(e) => folder(e.target.value)}
      />
      <div className="row">
        <Picker
          label="Language"
          value={reply === "Auto" ? t("自动语言", "Auto") : reply}
          choices={["Auto", "中文", "English"]}
          onChange={output}
        />
        <label className="isolate">
          <input
            type="checkbox"
            checked={isolate}
            onChange={(e) => setIsolate(e.target.checked)}
          />
          {t("隔离工作树", "Isolate")}
        </label>
        <button className="primary" onClick={send}>
          {t("发起任务", "Start task")}
        </button>
      </div>
    </div>
  );
  const holder = snap.leases.find((l) => l.thread === thread)?.writer;
  const elapsed = current?.started
    ? Math.max(
        0,
        Math.floor(
          ((active ? clock : current.updated) - current.started) / 1000,
        ),
      )
    : 0;
  const room = (
    <main className={"room " + (tab === 1 ? "visible" : "")}>
      <div className="row title">
        <h2>{thread ? "#" + thread.slice(0, 7) : t("作战室", "War room")}</h2>
        {thread ? (
          active ? (
            <button onClick={() => post("stop")}>{t("停止", "Stop")}</button>
          ) : (
            <button
              onClick={() =>
                remove(
                  "clear",
                  thread,
                  t(
                    "从列表移除此会话，保留审计元数据",
                    "Hide thread and retain audit metadata",
                  ),
                )
              }
            >
              {t("清空会话", "Clear thread")}
            </button>
          )
        ) : (
          status(t("本地中枢", "Local hub"))
        )}
      </div>
      {current && (
        <div className="telemetry">
          <strong>{current.state}</strong>
          <span>
            {t("写锁", "Lease")} {holder || "∅"}
          </span>
          <span>
            {t("会诊", "Hops")} {current.hops}/{current.max_hops}
          </span>
          <span>{elapsed}s</span>
          <span>${(current.cost || 0).toFixed(6)}</span>
          {active && (
            <button
              onClick={() =>
                post(
                  "transfer",
                  holder === "Specialist" ? "Executor" : "Specialist",
                )
              }
            >
              {t("移交至", "Transfer to")}{" "}
              {holder === "Specialist" ? "Executor" : "Specialist"}
            </button>
          )}
        </div>
      )}
      <div
        className="timeline"
        ref={timeline}
        onScroll={(e) => {
          const n = e.currentTarget;
          follow.current = n.scrollHeight - n.scrollTop - n.clientHeight < 80;
        }}
      >
        {!thread && (
          <div className="welcome">
            <h1>{t("今天要协作完成什么？", "What shall we work on?")}</h1>
            <p>
              {t(
                "裁判分诊，决策席规划，主刀席执行。需要时可邀请会诊。",
                "Judge routes the task, Planner prepares a plan, and the lead executes it.",
              )}
            </p>
            {!chosen("Judge").length && (
              <button onClick={setup}>
                {t("连接裁判 API", "Connect Judge API")}
              </button>
            )}
          </div>
        )}
        {events.map((e, i) =>
          e.role === "User" && !e.text ? null : e.kind === "delta" &&
            ["answer", "brief"].includes(
              events[i + 1]?.kind,
            ) ? null : e.kind === "phase" ? (
            <div key={e.seq} className="phase">
              {status(e.text, e.text !== "NeedsHuman")}
            </div>
          ) : e.kind === "channel" ? (
            <p key={e.seq}>
              {e.role} · {e.text}
            </p>
          ) : e.kind === "brief" || e.kind === "diff" ? (
            <Card key={e.seq} event={e} en={en} />
          ) : (
            <article
              key={e.seq}
              data-seat={e.role}
              className={e.role === "User" ? "user" : e.kind}
            >
              <strong>{e.role}</strong>
              <div>{e.text}</div>
            </article>
          ),
        )}
        {current?.isolated && !active && (
          <div className="actions">
            <button
              onClick={() =>
                api("apply", { id: thread })
                  .then(() => {
                    refresh();
                    notify(
                      t(
                        "已应用补丁并移除工作树",
                        "Applied and removed worktree",
                      ),
                    );
                  })
                  .catch(() =>
                    notify(
                      t(
                        "请检查补丁是否为空、已变化或与工作区冲突。",
                        "Check for empty, changed or conflicting patch.",
                      ),
                    ),
                  )
              }
            >
              {t("应用补丁到主工作区", "Apply patch to workspace")}
            </button>
            <button
              onClick={() =>
                remove(
                  "discard",
                  thread,
                  t(
                    "丢弃隔离修改并移除工作树",
                    "Discard changes and remove worktree",
                  ),
                )
              }
            >
              {t("丢弃并移除工作树", "Discard worktree")}
            </button>
          </div>
        )}
        {current?.state === "NeedsHuman" && (
          <button onClick={setup}>
            {t("检查席位配置", "Check connections")}
          </button>
        )}
      </div>
      <div className="bottom">
        {thread && (
          <>
            <div className="actions">
              <input
                aria-label="Interjection"
                placeholder={t("@席位 补充指令…", "@seat instructions…")}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing)
                    post("post");
                }}
                value={note}
                onChange={(e) => edit(e.target.value)}
              />
              <button onClick={() => post("post")}>{t("插话", "Post")}</button>
              {active && (
                <>
                  <button
                    onClick={() =>
                      post(current?.state === "Paused" ? "resume" : "pause")
                    }
                  >
                    {current?.state === "Paused"
                      ? t("继续", "Resume")
                      : t("暂停", "Pause")}
                  </button>
                  <button onClick={() => post("consult")}>
                    {t("会诊", "Consult")}
                  </button>
                </>
              )}
            </div>
          </>
        )}
        {composer}
      </div>
    </main>
  );
  const config = { command: snap.binary, args: ["mcp"] };
  const snippets = [
    [
      "Claude Code / Claude Desktop / Gemini CLI / Antigravity",
      JSON.stringify({ mcpServers: { libraport: config } }, null, 2),
    ],
    [
      "Codex",
      "[mcp_servers.libraport]\ncommand = " +
        JSON.stringify(snap.binary) +
        '\nargs = ["mcp"]',
    ],
    ["VeraFolio · 知隅", location.origin + "/v1\nlibraport/auto\nvk_lp_…"],
  ];
  const connections = (
    <>
      <section>
        <div className="row">
          <h2>{t("本机 CLI 与上游", "CLI and providers")}</h2>
          <button onClick={probe}>
            {busy ? t("探测中…", "Checking…") : t("一键探测", "Probe all")}
          </button>
        </div>
        {probes.map((r, i) => (
          <div className="row" key={i}>
            <span>
              {r.name} {r.path}
            </span>
            {status(
              r.ok ? t("就绪", "Ready") : t("检查配置", "Check settings"),
              r.ok,
            )}
          </div>
        ))}
      </section>
      <section>
        <h2>{t("通道", "Channels")}</h2>
        {snap.channels.map((c) => (
          <div className="row" key={c.name}>
            <span>
              {c.name} · {c.kind} · {c.model}{" "}
              {snap.cooldowns[c.name] > 0
                ? `${t("冷却", "Cooldown")} ${snap.cooldowns[c.name]}s`
                : ""}
            </span>
            <button
              onClick={() =>
                remove(
                  "delete",
                  c.name,
                  t(
                    "删除通道及引用它的席位绑定和别名",
                    "Delete channel and dependent bindings",
                  ),
                )
              }
            >
              {t("删除", "Delete")}
            </button>
          </div>
        ))}
        <div className="actions presets">
          {presets.map((p) => (
            <button
              className={p[0] === preset[0] ? "selected" : ""}
              key={p[0]}
              onClick={() => {
                type(p[0] === "Anthropic" ? "anthropic" : "openai");
                fill([...p]);
              }}
            >
              {p[0]}
            </button>
          ))}
        </div>
        <form
          key={preset[0] || "manual"}
          onSubmit={async (e) => {
            e.preventDefault();
            const f = e.currentTarget;
            const data = Object.fromEntries(new FormData(f));
            try {
              await api("save", {
                ...data,
                kind,
                price: Number(data.price || 0),
              });
              f.reset();
              fill([]);
              refresh();
              notify(t("探测通过，通道已保存", "Channel verified and saved"));
            } catch {
              fail();
            }
          }}
        >
          <Picker
            label="Type"
            value={kind}
            choices={["openai", "anthropic", "cli", "mcp"]}
            onChange={type}
          />
          <input
            name="name"
            defaultValue={preset[0] || ""}
            required
            placeholder={t("通道名，同名更新", "Name, reuse to edit")}
          />
          {kind !== "mcp" && (
            <input
              name="url"
              defaultValue={preset[1] || ""}
              required={kind !== "cli"}
              placeholder={
                kind === "cli"
                  ? t("可执行路径，留空自动查找", "Optional executable path")
                  : "https://api.openai.com/v1"
              }
            />
          )}
          <input
            name="model"
            defaultValue={preset[2] || ""}
            required
            placeholder={
              kind === "cli"
                ? "gemini / codex / claude / mock"
                : kind === "mcp"
                  ? "MCP clientInfo.name"
                  : "Model ID"
            }
          />
          {!["cli", "mcp"].includes(kind) && (
            <>
              <input
                name="key"
                defaultValue={preset[0] === "Local Ollama" ? "ollama" : ""}
                type="password"
                autoComplete="off"
                placeholder="API Key"
              />
              <input
                name="price"
                type="number"
                min="0"
                step="any"
                placeholder={t("每百万 Token 估价", "Price per million tokens")}
              />
            </>
          )}
          <button className="primary">
            {t("确认目标，探测并保存", "Confirm destination, probe and save")}
          </button>
        </form>
      </section>
      <section>
        <h2>{t("按顺序绑定主备通道", "Bind in fallback order")}</h2>
        <div className="actions">
          <Picker
            label="Role"
            choices={roles}
            value={seat}
            onChange={(r) => {
              role(r);
              bind(chosen(r));
            }}
          />
          {snap.channels
            .filter(
              (c) =>
                seat !== "Judge" || ["openai", "anthropic"].includes(c.kind),
            )
            .map((c) => (
              <button
                key={c.name}
                className={chain.includes(c.name) ? "selected" : ""}
                onClick={() =>
                  bind(
                    chain.includes(c.name)
                      ? chain.filter((n) => n !== c.name)
                      : [...chain, c.name],
                  )
                }
              >
                {c.name}
              </button>
            ))}
        </div>
        <p>
          {chain.join(" → ") ||
            t("选择已探测的通道", "Choose verified channels")}
        </p>
        <button
          onClick={() =>
            api("bind", { role: seat, chain })
              .then(() => {
                refresh();
                notify(t("席位已更新", "Seat updated"));
              })
              .catch(fail)
          }
        >
          {t("确认并切换", "Confirm and switch")}
        </button>
      </section>
      <section>
        <h2>{t("模型别名", "Model aliases")}</h2>
        {snap.aliases.map((a) => (
          <div className="row" key={a.name}>
            <button
              onClick={() => {
                nameAlias(a.name);
                setChain(a.chain);
              }}
            >
              {a.name} · {a.chain.join(" → ")}
            </button>
            <button
              onClick={() =>
                remove(
                  "unalias",
                  a.name,
                  t("移除此路由别名", "Remove route alias"),
                )
              }
            >
              {t("删除", "Delete")}
            </button>
          </div>
        ))}
        <input
          value={alias}
          placeholder={t("别名，例如 team/coding", "Alias, e.g. team/coding")}
          onChange={(e) => nameAlias(e.target.value)}
        />
        <div className="actions">
          {snap.channels
            .filter((c) => ["openai", "anthropic"].includes(c.kind))
            .map((c) => (
              <button
                key={c.name}
                className={routeChain.includes(c.name) ? "selected" : ""}
                onClick={() =>
                  setChain(
                    routeChain.includes(c.name)
                      ? routeChain.filter((n) => n !== c.name)
                      : [...routeChain, c.name],
                  )
                }
              >
                {c.name}
              </button>
            ))}
        </div>
        <p>
          {routeChain.join(" → ") ||
            t(
              "按主备顺序选择 API 通道",
              "Select API channels in fallback order",
            )}
        </p>
        <button
          onClick={() => {
            if (!routeChain.length) return setup();
            api("alias", { id: alias.trim(), chain: routeChain })
              .then(() => {
                refresh();
                nameAlias("");
                setChain([]);
                notify(t("别名已更新", "Alias saved"));
              })
              .catch(fail);
          }}
        >
          {t("确认并保存别名", "Confirm and save alias")}
        </button>
      </section>
      {snippets.map(([name, code]) => (
        <section key={name}>
          <div className="row">
            <strong>{name}</strong>
            <button onClick={() => copy(code)}>{t("复制", "Copy")}</button>
          </div>
          <pre>{code}</pre>
        </section>
      ))}
    </>
  );
  const keys = (
    <>
      <section>
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            try {
              const form = new FormData(e.currentTarget);
              const result = await api<{ key: string }>("issue", {
                quota: Number(form.get("quota")),
                consumer: form.get("consumer"),
                models: String(form.get("models"))
                  .split(",")
                  .map((x) => x.trim())
                  .filter(Boolean),
                rpm: Number(form.get("rpm")),
                daily: Number(form.get("daily")),
              });
              reveal(result.key);
              refresh();
            } catch {
              fail();
            }
          }}
        >
          <label>
            {t("消费方", "Consumer")}
            <input name="consumer" required defaultValue="local" />
          </label>
          <label>
            {t(
              "允许模型，逗号分隔，留空不限",
              "Models, comma separated, empty for all",
            )}
            <input name="models" />
          </label>
          <label>
            RPM
            <input
              type="number"
              required
              name="rpm"
              min="1"
              defaultValue={60}
            />
          </label>
          <label>
            {t("日预算 USD，0 不限", "Daily USD, 0 unlimited")}
            <input
              type="number"
              required
              name="daily"
              step="any"
              min="0"
              defaultValue={0}
            />
          </label>
          <label>
            {t("请求次数", "Requests")}{" "}
            <input
              name="quota"
              type="number"
              required
              min="1"
              defaultValue={1000}
            />
          </label>
          <button className="primary">{t("签发密钥", "Issue key")}</button>
        </form>
        {secret && (
          <>
            <p>{t("仅本次显示，请立即复制。", "Shown once. Copy now.")}</p>
            <code>{secret}</code>
            <div className="actions">
              <button onClick={() => copy(secret)}>{t("复制", "Copy")}</button>
              <button onClick={() => reveal("")}>{t("隐藏", "Hide")}</button>
            </div>
          </>
        )}
      </section>
      {snap.keys.map((k) => {
        const sampling = k.expires > Date.now() / 1000;
        return (
          <section key={k.id}>
            <strong>
              {k.consumer} · #{k.id.slice(0, 8)}
            </strong>
            <p>
              {k.models.join(", ") || "*"} · {k.rpm || "∞"} RPM · USD{" "}
              {k.daily || "∞"}
            </p>
            <p>
              {t("剩余调用", "Remaining")} {k.remaining}
            </p>
            <div className="actions">
              <button
                onClick={() =>
                  api("sample", { id: k.id, seconds: sampling ? 0 : 300 })
                    .then(refresh)
                    .catch(fail)
                }
              >
                {sampling
                  ? t("停止并清除采样", "Stop and purge")
                  : t("采样请求正文 5 分钟", "Capture prompts for 5 min")}
              </button>
              <button
                onClick={() =>
                  remove(
                    "revoke",
                    k.id,
                    t(
                      "吊销后该密钥的所有客户端将失去访问权限",
                      "Revoke access for all clients using this key",
                    ),
                  )
                }
              >
                {t("吊销", "Revoke")}
              </button>
            </div>
          </section>
        );
      })}
    </>
  );
  const samples = snap.samples.filter((s) => s.expires * 1000 > clock);
  const commands = [
    ...links,
    ["probe", t("一键探测", "Probe all")],
    ...snap.threads.map((r) => [
      "/threads/" + r.thread,
      r.state + " · " + r.thread,
    ]),
  ].filter(([, name]) => name.toLowerCase().includes(query.toLowerCase()));
  const jump = (dest: string) => {
    palette.current?.close();
    if (dest === "probe") {
      go("/switchboard");
      probe();
      return;
    }
    if (dest.startsWith("/threads/")) select(dest.slice(9));
    go(dest);
  };
  const pages: Record<string, ReactNode> = {
    "/switchboard": connections,
    "/keys": keys,
    "/ledger": snap.ledger.length ? (
      snap.ledger.map((m, i) => (
        <section key={i}>
          <div className="row">
            <strong>
              {[m.consumer, m.channel].filter(Boolean).join(" · ") ||
                t("模型目录", "Models")}
            </strong>
            {status(String(m.status), m.status === 200)}
          </div>
          <p>
            {[
              ["TTFT", m.ttft, " ms"],
              ["TPOT", m.tpot, " ms"],
              [t("总计", "Total"), m.ms, " ms"],
              [t("切备", "Hops"), m.hops, ""],
              [t("估价", "Cost"), m.cost, ""],
            ]
              .filter(([, n]) => Number.isFinite(n))
              .map(([label, n, unit]) => `${label} ${n}${unit}`)
              .join(" · ")}
          </p>
          <pre>
            {m.attempts
              ?.map((a) => `${a.name} ${a.status} (${a.ms}ms)`)
              .join(" → ")}
          </pre>
          <pre>{JSON.stringify(m.usage, null, 2)}</pre>
        </section>
      ))
    ) : (
      <p>{t("网关请求完成后显示用量。", "Usage appears after requests.")}</p>
    ),
  };
  pages["/connect"] = connections;
  pages["/gateway"] = (
    <>
      {keys}
      <section>
        <details className="samples">
          <summary>
            {t("有效采样", "Active samples")} · {samples.length}
          </summary>
          {samples.map((s) => (
            <article key={s.id}>
              <strong>
                #{s.keyid.slice(0, 8)} · {Math.ceil(s.expires - clock / 1000)} s
              </strong>
              <pre>
                {s.prompt}
                {s.truncated ? "…" : ""}
              </pre>
            </article>
          ))}
          {!samples.length && (
            <p>
              {t(
                "开启采样后，发送请求即可查看。",
                "Enable sampling and send a request.",
              )}
            </p>
          )}
        </details>
      </section>
      <h2>{t("请求账本", "Ledger")}</h2>
      {pages["/ledger"]}
    </>
  );
  if (locked)
    return (
      <main className="page">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            token = String(new FormData(e.currentTarget).get("token"));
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
      <dialog className="palette" ref={palette}>
        <input
          autoFocus
          aria-label="Quick switch"
          value={query}
          onChange={(e) => search(e.target.value)}
          placeholder={t(
            "搜索页面、会话或探测",
            "Find a view, thread or probe",
          )}
          onKeyDown={(e) => {
            if (
              e.key === "Enter" &&
              !e.nativeEvent.isComposing &&
              commands.length
            )
              jump(commands[0][0]);
          }}
        />
        {commands.map(([dest, name]) => (
          <button key={dest} onClick={() => jump(dest)}>
            {name}
          </button>
        ))}
        <button onClick={() => palette.current?.close()}>Esc</button>
      </dialog>
      <header>
        <Brand dark={dark} home={() => go("/")} />
        <div className="actions">
          <button onClick={() => lang(!en)}>{en ? "中文" : "EN"}</button>
          <button onClick={() => theme(!dark)}>
            {dark ? t("浅色", "Light") : t("深色", "Dark")}
          </button>
        </div>
      </header>
      {route === "/" || route.startsWith("/threads/") ? (
        <>
          <div className="mobile">
            {[
              t("会话", "Threads"),
              t("作战室", "Room"),
              t("席位", "Seats"),
            ].map((s, i) => (
              <button
                key={i}
                className={tab === i ? "selected" : ""}
                onClick={() => pane(i)}
              >
                {s}
              </button>
            ))}
          </div>
          <div className="layout">
            {side}
            {room}
            {seats}
          </div>
        </>
      ) : (
        <main className="page">
          <div>
            <div className="row">
              <button onClick={() => go(thread ? "/threads/" + thread : "/")}>
                {t("返回作战室", "Back to room")}
              </button>
              <h2>{links.find((l) => l[0] === route)?.[1]}</h2>
            </div>
            {pages[route]}
          </div>
        </main>
      )}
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
