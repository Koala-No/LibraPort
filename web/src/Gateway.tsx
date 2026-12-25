import { useState } from "react";
import { api } from "./api";
import type { ConsoleState } from "./main";
export function Gateway({
  t,
  clock,
  route,
  snap,
  secret,
  reveal,
  fail,
  refresh,
  remove,
  copy,
  status,
}: ConsoleState) {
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
  const [filter, setFilter] = useState("");
  const matches = snap.ledger.filter((m) =>
    [m.consumer, m.channel, m.request_id, m.status]
      .join(" ")
      .toLowerCase()
      .includes(filter.trim().toLowerCase()),
  );
  const ledger = matches.length ? (
    matches.map((m, i) => (
      <section key={i}>
        <div className="row">
          <strong>
            {[m.consumer, m.channel].filter(Boolean).join(" · ") ||
              t("模型目录", "Models")}
          </strong>
          {status(
            m.status ? String(m.status) : t("进行中", "In progress"),
            m.status === 200,
          )}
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
        {m.billing && (
          <div className="billing">
            {[
              t("输入", "Input"),
              t("输出", "Output"),
              t("缓存", "Cached"),
              t("推理", "Reasoning"),
            ].map((label, i) => (
              <div key={label}>
                {label} · {m.billing?.tokens[i]}
                <strong>{m.billing?.costs[i].toFixed(8)}</strong>
              </div>
            ))}
          </div>
        )}
        <details>
          <summary>
            {t("用量明细", "Usage")} · {m.request_id}
          </summary>
          <pre>{JSON.stringify(m.usage, null, 2)}</pre>
        </details>{" "}
      </section>
    ))
  ) : (
    <p>
      {filter
        ? t("没有匹配的请求", "No matching requests")
        : t("网关请求完成后显示用量。", "Usage appears after requests.")}
    </p>
  );

  return (
    <>
      {route !== "/ledger" && (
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
                    #{s.keyid.slice(0, 8)} ·{" "}
                    {Math.ceil(s.expires - clock / 1000)} s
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
        </>
      )}
      {route !== "/keys" && (
        <>
          <div className="row ledger-search">
            {route === "/gateway" && <h2>{t("请求账本", "Ledger")}</h2>}
            <input
              type="search"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={t(
                "搜索消费方、通道、状态码或请求 ID",
                "Search consumer, channel, status or request ID",
              )}
            />
          </div>
          {ledger}
        </>
      )}
    </>
  );
}
