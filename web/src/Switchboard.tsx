import { useState } from "react";
import { api, roles } from "./api";
import { Picker } from "./Picker";
import type { ConsoleState } from "./main";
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
const prices = [
  ["input_price", "输入", "Input", "0"],
  ["output_price", "输出", "Output", "0"],
  ["cached_input_price", "缓存读取", "Cached input", "Input"],
  ["reasoning_price", "推理", "Reasoning", "Output"],
];
export function Switchboard({
  t,
  snap,
  notify,
  probes,
  kind,
  type,
  preset,
  fill,
  alias,
  nameAlias,
  routeChain,
  setChain,
  chain,
  bind,
  seat,
  role,
  busy,
  fail,
  refresh,
  remove,
  copy,
  chosen,
  setup,
  probe,
  status,
}: ConsoleState) {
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
  const [panel, setPanel] = useState(0);
  const [strategy, setStrategy] = useState("priority");
  const policies = [
    ["priority", t("配置顺序", "Priority")],
    ["lowest_ttft", t("首字最快", "Lowest TTFT")],
    ["lowest_cost", t("单价最低", "Lowest cost")],
  ];
  function policy(value: string, change: (key: string) => void) {
    return (
      <Picker
        label={t("路由策略", "Routing strategy")}
        value={policies.find(([key]) => key === value)?.[1] ?? ""}
        choices={policies.map(([, label]) => label)}
        onChange={(label) =>
          change(policies.find(([, text]) => text === label)?.[0] ?? "priority")
        }
      />
    );
  }
  const panels = [
    t("通道管理", "Providers"),
    t("席位绑定", "Seats"),
    t("模型别名", "Aliases"),
    t("客户端接入", "Clients"),
  ];
  const connections = (
    <>
      <div className="tabs">
        {panels.map((name, index) => (
          <button
            key={name}
            aria-pressed={panel === index}
            className={panel === index ? "selected" : ""}
            onClick={() => setPanel(index)}
          >
            {name}
          </button>
        ))}
      </div>
      <div hidden={panel !== 0}>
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
                {status(
                  snap.health[c.name]?.state ?? "healthy",
                  !snap.health[c.name]?.seconds,
                )}
                · EWMA TTFT {snap.health[c.name]?.ttft_ms?.toFixed(1) ?? "N/A"}{" "}
                ms
                <br />
                {t(
                  "输入 / 输出 / 缓存 / 推理",
                  "Input / Output / Cache / Reasoning",
                )}{" "}
                ·{" "}
                {[
                  c.input_price ?? c.price,
                  c.output_price ?? c.price,
                  c.cached_input_price ?? c.input_price ?? c.price,
                  c.reasoning_price ?? c.output_price ?? c.price,
                ].join(" / ")}
              </span>
              {["openai", "anthropic"].includes(c.kind) && (
                <button
                  onClick={() => {
                    type(c.kind);
                    fill([
                      c.name,
                      c.url,
                      c.model,
                      String(c.input_price ?? c.price),
                      String(c.output_price ?? c.price),
                      String(c.cached_input_price ?? ""),
                      String(c.reasoning_price ?? ""),
                    ]);
                  }}
                >
                  {t("编辑", "Edit")}
                </button>
              )}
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
            key={JSON.stringify(preset)}
            onSubmit={async (e) => {
              e.preventDefault();
              const f = e.currentTarget;
              const data = Object.fromEntries(new FormData(f));
              try {
                await api("save", {
                  ...data,
                  kind,
                  ...Object.fromEntries(
                    prices.map(([name]) => [
                      name,
                      data[name] ? Number(data[name]) : null,
                    ]),
                  ),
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
                  defaultValue={
                    preset.length === 3 && preset[0] === "Local Ollama"
                      ? "ollama"
                      : ""
                  }
                  type="password"
                  autoComplete="off"
                  placeholder="API Key"
                />
                {prices.map(([name, cn, en, hint], index) => (
                  <label key={name}>
                    {t(cn, en)} / 1M
                    <input
                      name={name}
                      type="number"
                      min="0"
                      step="any"
                      defaultValue={preset[index + 3] ?? ""}
                      placeholder={hint}
                    />
                  </label>
                ))}{" "}
              </>
            )}
            <button className="primary">
              {t("确认目标，探测并保存", "Confirm destination, probe and save")}
            </button>
          </form>
        </section>
      </div>
      <section hidden={panel !== 1}>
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
      <section hidden={panel !== 2}>
        <h2>libraport/auto</h2>
        {policy(snap.auto_strategy, (value) =>
          api("alias", { id: "libraport/auto", strategy: value })
            .then(refresh)
            .catch(fail),
        )}
        <p>
          {t(
            "首字耗时按近期表现加权，单价按输入与输出之和比较。",
            "TTFT uses a moving average. Price combines input and output rates.",
          )}
        </p>
        <h2>{t("模型别名", "Model aliases")}</h2>
        {snap.aliases.map((a) => (
          <div className="row" key={a.name}>
            <button
              onClick={() => {
                nameAlias(a.name);
                setChain(a.chain);
                setStrategy(a.strategy);
              }}
            >
              {a.name} · {a.chain.join(" → ")} ·{" "}
              {policies.find(([key]) => key === a.strategy)?.[1]}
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
        {policy(strategy, setStrategy)}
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
            api("alias", { id: alias.trim(), chain: routeChain, strategy })
              .then(() => {
                refresh();
                nameAlias("");
                setStrategy("priority");
                setChain([]);
                notify(t("别名已更新", "Alias saved"));
              })
              .catch(fail);
          }}
        >
          {t("确认并保存别名", "Confirm and save alias")}
        </button>
      </section>
      {panel === 3 &&
        snippets.map(([name, code]) => (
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
  return connections;
}
