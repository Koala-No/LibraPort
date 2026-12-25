import {
  ArrowUp,
  Folder,
  Users,
  CodeXml,
  ClipboardList,
  ScanSearch,
} from "lucide-react";
import { api, roles, labels, defaults, type EventRow } from "./api";
import { Picker } from "./Picker";
import type { ConsoleState } from "./main";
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
export function WarRoom({
  en,
  t,
  clock,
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
  isolate,
  setIsolate,
  timeline,
  follow,
  go,
  fail,
  refresh,
  remove,
  current,
  active,
  chosen,
  setup,
  status,
}: ConsoleState) {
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
          if (
            (e.ctrlKey || e.metaKey) &&
            e.key === "Enter" &&
            !e.nativeEvent.isComposing
          )
            send();
        }}
      />
      <label className="folder">
        <Folder />
        <input
          aria-label="Workspace"
          placeholder={workspace || snap.workspace || "Workspace"}
          value={workspace}
          onChange={(e) => folder(e.target.value)}
        />
      </label>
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
        <button onClick={() => pane(2)}>
          <Users />
          {writer}
        </button>
        <button
          className="primary"
          title="Ctrl + Enter"
          aria-label={t("发起任务", "Start task")}
          onClick={send}
        >
          <ArrowUp />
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
  const shortcuts = [
    {
      Icon: ClipboardList,
      label: t("制定计划", "Plan"),
      text: t(
        "请分析当前项目，给出分步实施计划和验收标准。",
        "Review this project and propose an implementation plan with acceptance criteria.",
      ),
    },
    {
      Icon: ScanSearch,
      label: t("审查代码", "Review"),
      text: t(
        "请审查当前工作区的改动，按严重程度列出问题和相关文件。",
        "Review changes in this workspace and list issues by severity and file.",
      ),
    },
    {
      Icon: CodeXml,
      label: t("排查故障", "Debug"),
      text: t(
        "请定位以下故障的根因，并给出最小修复方案：",
        "Find the root cause and propose a minimal fix for the following issue: ",
      ),
    },
  ];
  const home = (
    <main className="home">
      <div>
        <h1>
          <img src="/brand/logo.svg" alt="" />
          {t("今天要协作完成什么？", "What shall we work on?")}
        </h1>
        {composer}
        <div className="shortcuts">
          {shortcuts.map(({ Icon, label, text }) => (
            <button
              key={label}
              onClick={() => {
                draft((old) =>
                  old ? [old, text].join(String.fromCharCode(10)) : text,
                );
                document.querySelector("textarea")?.focus();
              }}
            >
              <Icon />
              {label}
            </button>
          ))}
        </div>
        {!chosen("Judge").length && (
          <button onClick={setup}>
            {t("连接裁判 API", "Connect Judge API")}
          </button>
        )}
      </div>
    </main>
  );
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
  return (
    <div className="layout">
      {thread ? room : home}
      {tab === 2 && seats}
    </div>
  );
}
