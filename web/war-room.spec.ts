import { test, expect } from "@playwright/test";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
const windows = process.platform === "win32";
const exe = (name: string) =>
  resolve("../target/debug", name + (windows ? ".exe" : ""));
const base = "http://127.0.0.1:18787";
test.use({
  channel: windows ? "chrome" : undefined,
  viewport: { width: 1440, height: 900 },
});
const chaosTest = test.extend<{
  fixture: {
    admin: (op: string, data?: object) => Promise<any>;
    env: NodeJS.ProcessEnv;
  };
}>({
  fixture: async ({ request }, use) => {
    test.setTimeout(65000);
    const home = mkdtempSync(join(tmpdir(), "libraport-"));
    const env = {
      ...process.env,
      LIBRAPORT_BIND: "127.0.0.1:18787",
      LIBRAPORT_ADMIN_TOKEN: "chaos-admin",
      LIBRAPORT_DATA_DIR: home,
      LIBRAPORT_WEB: resolve("dist"),
    };
    const chaos = spawn(exe("examples/chaos"), [], { stdio: "inherit" });
    const server = spawn(exe("libraport"), ["serve"], {
      env,
      stdio: "inherit",
    });
    const admin = async (op: string, data = {}) => {
      const response = await request.post(base + "/api/admin/" + op, {
        headers: { Authorization: "Bearer chaos-admin" },
        data,
      });
      expect(response.ok(), op).toBeTruthy();
      return response.json();
    };
    try {
      await expect
        .poll(async () => {
          if (server.exitCode !== null || chaos.exitCode !== null)
            throw Error("Test ports unavailable");
          return Promise.all(
            [base, "http://127.0.0.1:18789/v1/models"].map((url) =>
              request
                .get(url)
                .then((r) => r.status())
                .catch(() => 0),
            ),
          );
        })
        .toEqual([200, 200]);
      await use({ admin, env });
    } finally {
      for (const child of [server, chaos])
        if (child.exitCode === null)
          await new Promise<void>((done) => {
            child.once("exit", () => done());
            child.kill();
          });
      rmSync(home, { recursive: true, force: true, maxRetries: 3 });
    }
  },
});
chaosTest(
  "Chaos relay and shared gateway",
  async ({ page, request, fixture }) => {
    const { admin, env } = fixture;

    const health = JSON.parse(
      execFileSync(exe("libraport"), ["doctor", "--json"], {
        env,
        timeout: 35000,
        encoding: "utf8",
      }),
    );
    expect(health.sqlite).toBe("ok");
    await page.goto(base);
    const click = (name: string) =>
      page.getByRole("button", { name, exact: true }).click();
    expect(
      (
        await request.post(base + "/api/admin/state", {
          headers: { "x-libraport": "console" },
          data: {},
        })
      ).status(),
    ).toBe(403);
    const login = async () => {
      await page.getByLabel("管理员令牌").fill("chaos-admin");
      await click("连接");
    };
    await login();
    await expect(page).toHaveURL(base + "/switchboard");
    await page
      .context()
      .grantPermissions(["clipboard-read", "clipboard-write"]);
    await click("客户端接入");
    await page.getByRole("button", { name: "复制" }).first().click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toContain(
      "mcpServers",
    );
    await click("通道管理");
    await click("一键探测");
    await expect(
      page.getByText("gemini", { exact: false }).first(),
    ).toBeVisible({ timeout: 35000 });
    await admin("save", {
      name: "Chaos",
      kind: "openai",
      url: "http://127.0.0.1:18789/v1",
      model: "mock",
      key: "dummy",
    });
    for (const role of ["Judge", "Planner", "Executor", "Specialist"])
      await admin("bind", { role, chain: ["Chaos"] });
    await click("返回作战室");
    await click("席位");
    await expect(page.getByText("已绑定")).toHaveCount(4);
    const task = page.getByLabel("任务目标");
    await task.fill("请验证响应");
    await click("发起任务");
    await expect(page.locator(".delta").first()).toBeVisible();
    await task.fill("下一条任务");
    await page.getByLabel("Interjection").fill("补充草稿");
    await expect(task).toBeEditable();
    await click("暂停");
    await expect(page.locator(".phase").last()).toHaveText("Paused");
    await click("插话");
    await expect(page.locator(".user").last()).toContainText("补充草稿");
    await click("继续");
    await expect(page.locator(".phase").last()).not.toHaveText("Paused");
    for (const [width, height] of [
      [1440, 900],
      [360, 800],
    ]) {
      await page.setViewportSize({ width, height });
      for (const mode of ["light", "dark"]) {
        if (
          ((await page.locator("html").getAttribute("class")) || "").includes(
            "dark",
          ) !==
          (mode === "dark")
        )
          await click(mode === "dark" ? "深色" : "浅色");
        await expect(page.locator(".telemetry")).toBeInViewport();
        await expect(task).toBeInViewport();
        expect(
          await page.evaluate(() => document.body.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await page.screenshot({
          path: "../target/room-" + width + "-" + mode + ".png",
        });
      }
    }
    await expect(page.locator(".telemetry")).toContainText("写锁 Executor", {
      timeout: 15000,
    });
    await page.getByLabel("Interjection").fill("@Specialist");
    await click("移交至 Specialist");
    await expect(page.locator(".telemetry")).toContainText("写锁 Specialist");
    await expect(
      page.locator(".timeline").getByText("Done", { exact: true }),
    ).toBeVisible({
      timeout: 18000,
    });
    await expect(page.locator("details")).toHaveCount(1);
    await page.locator("details summary").click();
    await expect(page.locator("details[open]")).toHaveCount(1);
    const thread = (await admin("state")).threads[0].thread;
    const call = (name: string, args: object) => ({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: { name, arguments: args },
    });
    const res = await request.post(base + "/mcp", {
      headers: { Authorization: "Bearer chaos-admin" },
      data: call("thread_post", { thread, text: "MCP marker" }),
    });
    expect((await res.json()).result.isError).toBe(false);
    const read = execFileSync(exe("libraport"), ["mcp"], {
      input: JSON.stringify(call("thread_read", { thread })) + "\n",
      env,
      timeout: 5000,
      encoding: "utf8",
    });
    expect(read).toContain("MCP marker");
    await page.goto(base + "/gateway");
    await login();
    await click("签发密钥");
    const key = await page.locator("code").innerText();
    const headers = { Authorization: "Bearer " + key };
    const r = await request.post(base + "/v1/chat/completions", {
      headers,
      data: {
        model: "libraport/auto",
        stream: true,
        messages: [{ role: "user", content: "mock" }],
      },
    });
    expect((await r.text()).includes("[DONE]")).toBeTruthy();
    await click("吊销");
    await page.getByRole("button", { name: /撤销/ }).click();
    expect((await request.get(base + "/v1/models", { headers })).status()).toBe(
      200,
    );
  },
);
chaosTest(
  "gateway telemetry and sampling",
  async ({ page, request, fixture }) => {
    const { admin, env } = fixture;
    await admin("save", {
      name: "Chaos",
      kind: "openai",
      url: "http://127.0.0.1:18789/v1",
      model: "mock",
      key: "dummy",
    });
    await admin("bind", { role: "Judge", chain: ["Chaos"] });
    await admin("dispatch_task", { text: "mock" });
    const { key } = await admin("issue", { consumer: "local" });
    await page.goto(base + "/switchboard");
    await page.getByLabel("管理员令牌").fill("chaos-admin");
    await page.getByRole("button", { name: "连接", exact: true }).click();
    await page.getByText("Anthropic", { exact: true }).click();
    await expect(page.locator("[name=url]")).toHaveValue(
      "https://api.anthropic.com/v1",
    );
    await page.keyboard.press("Control+k");
    await page.getByRole("dialog").getByText("密钥与账本").click();
    await page.getByText("采样请求正文 5 分钟").click();
    await expect(page.getByText("停止并清除采样")).toBeVisible();
    const r = await request.post(base + "/v1/responses", {
      headers: { Authorization: "Bearer " + key },
      data: { model: "mock", input: "sample marker" },
    });
    expect(r.ok()).toBeTruthy();
    await page.locator(".samples summary").click();
    await expect(page.locator(".samples pre")).toContainText("sample marker");
    const row = page
      .locator("section")
      .filter({ hasText: "room:Judge" })
      .first();
    await expect(row).toContainText(
      /TTFT \d+ ms · TPOT \d+ ms · 总计 \d+ ms · 切备 0/,
    );
    for (const [width, height] of [
      [1440, 900],
      [360, 800],
    ]) {
      await page.setViewportSize({ width, height });
      for (const mode of ["dark", "light"]) {
        if (
          (await page
            .locator("html")
            .evaluate((el) => el.classList.contains("dark"))) !==
          (mode === "dark")
        )
          await page
            .getByRole("button", {
              name: mode === "dark" ? "深色" : "浅色",
              exact: true,
            })
            .click();
        await page
          .locator(".samples")
          .evaluate((el) => el.scrollIntoView({ block: "start" }));
        await expect(row).toBeInViewport();
        await expect(page.locator(".samples pre")).toBeInViewport();
        expect(
          await page
            .locator(".page")
            .evaluate((el) => el.scrollWidth <= el.clientWidth),
        ).toBe(true);
        await page.screenshot({
          path: `../target/gateway-${width}-${mode}.png`,
        });
      }
    }
    await page.getByText("停止并清除采样").click();
    await expect(page.locator(".samples pre")).toHaveCount(0);
  },
);

chaosTest("v03 relay and four-rate ledger", async ({ page, fixture }) => {
  const { admin, env } = fixture;
  const workspace = join(env.LIBRAPORT_DATA_DIR!, "sample");
  execFileSync("git", [
    "clone",
    "--quiet",
    "--no-hardlinks",
    resolve(".."),
    workspace,
  ]);
  writeFileSync(join(workspace, "draft.txt"), "local draft");
  await admin("save", {
    name: "Chaos",
    kind: "openai",
    url: "http://127.0.0.1:18789/v1",
    model: "mock",
    key: "dummy",
    input_price: 2,
    output_price: 8,
    cached_input_price: 0.5,
    reasoning_price: 12,
  });
  for (const role of ["Judge", "Planner", "Executor", "Specialist"])
    await admin("bind", { role, chain: ["Chaos"] });
  const open = async (path: string) => {
    await page.goto(base + path);
    await page.getByLabel("管理员令牌").fill("chaos-admin");
    await page.getByRole("button", { name: "连接", exact: true }).click();
  };
  await open("/switchboard");
  await page.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(page.locator('[name="reasoning_price"]')).toHaveValue("12");
  for (const name of ["input", "output", "cached_input", "reasoning"])
    await expect(page.locator('[name="' + name + '_price"]')).toHaveCount(1);
  await page.getByRole("button", { name: "席位绑定" }).click();
  await expect(page.getByText("按顺序绑定主备通道")).toBeVisible();
  await page.getByRole("button", { name: "返回作战室" }).click();
  await page.getByText("审查代码").click();
  await expect(page.getByLabel("任务目标")).toHaveValue(/审查/);
  await page.getByLabel("任务目标").fill("");
  await page.getByLabel("Workspace").fill(workspace);
  await page.getByLabel("隔离工作树").check();
  await page
    .getByLabel("任务目标")
    .fill("检查模型路由，验证模拟上游返回 200。");
  await page.getByRole("button", { name: "发起任务" }).click();
  await page.waitForURL("**/threads/*");
  const thread = new URL(page.url()).pathname.split("/").pop()!;
  await expect(page.getByText(/从 HEAD 开始/)).toBeAttached();
  const brief = page.locator(".brief").first();
  await expect(brief).toBeVisible({ timeout: 15000 });
  writeFileSync(
    join(env.LIBRAPORT_DATA_DIR!, "worktrees", thread, "check.json"),
    '{"expected_status": 200}\n',
  );
  await brief.locator("summary").click();
  await expect(page.getByLabel("任务目标")).toBeEditable();
  await expect(page.getByLabel("Interjection")).toBeEditable();
  const capture = async (name: string, width: number, dark: boolean) => {
    await page.setViewportSize({ width, height: width === 360 ? 800 : 900 });
    if (
      (await page
        .locator("html")
        .evaluate((el) => el.classList.contains("dark"))) !== dark
    )
      await page
        .getByRole("button", { name: dark ? "深色" : "浅色", exact: true })
        .click();
    await expect(page.locator("html")).toHaveClass(
      dark ? /dark/ : /^(?!.*dark)/,
    );
    if (name === "gateway") {
      await page
        .getByRole("heading", { name: "请求账本" })
        .evaluate((el) => el.scrollIntoView());
      await expect(page.locator(".billing").first()).toBeInViewport();
    } else if (name !== "home") {
      await expect(page.locator(".telemetry")).toBeInViewport();
      await expect(page.getByLabel("任务目标")).toBeInViewport();
    }
    expect(
      await page
        .locator("main")
        .evaluate((el) => el.scrollWidth <= el.clientWidth),
    ).toBeTruthy();
    await page.screenshot({
      path:
        "../target/v03/" +
        name +
        "-" +
        width +
        "-" +
        (dark ? "dark" : "light") +
        ".png",
    });
  };
  await capture("room", 1440, true);
  await expect(page.getByText(/Git diff/).first()).toBeVisible({
    timeout: 15000,
  });
  await page
    .getByText(/Git diff/)
    .first()
    .click();
  await expect(page.getByText(/expected_status/).first()).toBeVisible();
  await page
    .locator(".brief")
    .last()
    .evaluate((el) => el.scrollIntoView({ block: "center" }));
  await expect(page.getByText(/expected_status/).first()).toBeInViewport();
  await capture("diff", 1440, true);
  for (const width of [1440, 360])
    for (const dark of [false, true])
      if (width !== 1440 || !dark) await capture("room", width, dark);
  await open("/gateway");
  await expect(page.locator(".billing").first()).toContainText("0.00007200");
  await expect(page.getByText(/TTFT.*TPOT/).first()).toBeVisible();
  for (const width of [1440, 360])
    for (const dark of [true, false]) await capture("gateway", width, dark);
  await page.getByRole("searchbox").fill("missing-channel");
  await expect(page.getByText("没有匹配的请求")).toBeVisible();
  await open("/");
  await expect(page.getByLabel("任务目标")).toBeVisible();
  for (const width of [1440, 360])
    for (const dark of [false, true]) await capture("home", width, dark);
  await admin("discard", { id: thread });
});
