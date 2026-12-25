<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/lockup-dark.svg"><img src="docs/assets/brand/lockup-light.svg" width="440" alt="LibraPort · 枢衡"></picture></p>

# LibraPort · 枢衡 v0.5.0

枢衡把多家模型、本机 CLI 和 MCP 客户端接到同一个作战室。知隅可以通过一个本地地址调用模型，在枢衡里切换上游和查看用量。

## 工作区

从首页选择计划、审查或排障，填写目标与目录后按 Ctrl+Enter。侧栏按最近活动排列会话，Ctrl+K 可以查找页面与任务。右上角展开席位，查看通道顺序与写锁。切换任务时各自保留插话草稿。会话标题取自内存中的任务目标，重启后回退为会话 ID。

![新建任务](docs/assets/v03/home-1440-dark.png)

![执行中的交接单与实时计量](docs/assets/v03/room-1440-dark.png)

![请求账本与四类 Token 成本](docs/assets/v03/gateway-1440-dark.png)

[工作树差异](docs/assets/v03/diff-1440-dark.png) · [手机作战室](docs/assets/v03/room-360-dark.png) · [手机账本](docs/assets/v03/gateway-360-dark.png)

## 架构与测量

```mermaid
flowchart LR
    UI[React 工作区] <-->|HTTP / SSE| Hub[协作与写锁]
    MCP[MCP stdio / HTTP] --> Hub
    Hub --> CLI[CLI 与 Git 工作树]
    Hub --> Pool[通道池与半开探针]
    Client[模型客户端] --> GW[VirtualKey 与预算预留]
    GW --> Pool
    Pool --> Up[多厂商 API]
    GW --> DB[(SQLite WAL)]
    Hub --> DB
    DB --> Metrics[账本与 Prometheus]
```

v0.3.0 → v0.5.0，WSL2 Release 回环，每组 500 次。附加延迟取网关与直连同分位数之差。

|协议|并发|附加 P50 (ms)|附加 P95 (ms)|附加 P99 (ms)|倍率 P50 / P95 / P99|
|---|---:|---:|---:|---:|---:|
|JSON|1|11.110 → 0.220|15.755 → -0.025|25.266 → 0.036|50.5× / 波动 / 701.8×|
|JSON|20|131.270 → 0.821|448.170 → 1.362|704.317 → 1.826|159.9× / 329.1× / 385.7×|
|JSON|100|674.877 → 3.474|2322.274 → 14.449|3280.730 → 14.631|194.3× / 160.7× / 224.2×|
|SSE|1|51.569 → 0.195|55.472 → 0.375|70.998 → 1.841|264.5× / 147.9× / 38.6×|
|SSE|20|167.613 → 0.613|1374.354 → 0.994|4082.187 → 5.035|273.4× / 1382.6× / 810.8×|
|SSE|100|562.598 → 1.580|2339.055 → -0.870|3153.562 → -0.476|356.1× / 波动 / 波动|

100 并发 SSE 的直连 P99 高于代理，负差值来自独立采样波动。100 条流全部取消后，模拟上游在 7.466 ms 内回收 100/100，服务 RSS 采样峰值 28768 KiB。[基准与复现](docs/benchmark.md) · [缓存、批量提交和 TCP_NODELAY](docs/adr/0005-hot-path-cache-microbatch-and-tcp-nodelay.md) · [实测范围](docs/evaluation.md)

在「连接 → 模型别名」为 `libraport/auto` 和各别名独立选择配置顺序、首字最快或单价最低。首字按 EWMA 升序，未测通道按原顺序排在已测之后。单价按输入与输出之和升序，同价比较首字耗时。冷却期跳过，到期只允许一个半开探针。

通过响应头 `x-libraport-request-id` 在「请求账本」筛选最近 50 条记录，也可按消费方、通道或状态码查询。通道页显示首 Token 时延 EWMA 和熔断状态。四项单价分别对应普通输入、普通输出、缓存读取和推理，每百万 Token 以美元计价。旧通道沿用原单价。`GET /metrics` 提供 Prometheus 文本指标，启用管理员令牌时需携带 Bearer 令牌。

## 下载与许可

v0.5.0 可按下方步骤从源码构建。推送版本标签后，[发布工作流](.github/workflows/release.yml)生成 Windows x64 ZIP、Linux x64 tar.gz 和 SHA256SUMS.txt。构建前端后执行 `cargo build --release --locked --bin libraport`，单独复制生成的可执行文件即可启动。设置 `LIBRAPORT_WEB` 可指定外部控制台目录，编译时缺少前端产物则默认读取工作目录的 `web/dist`。

[下载历史版本 v0.1.0](https://github.com/Koala-No/LibraPort/releases/tag/v0.1.0)。解压后进入包根目录。Windows x64 双击 `start.cmd`，Linux x86-64 运行 `./libraport serve`。Linux 包在 Ubuntu 26.04 构建，依赖 OpenSSL 3。打开 <http://127.0.0.1:8787/>。

本项目采用 [MIT-FC 1.0](LICENSE) 源码可用许可证。第 2 条限制 Anthropic 及相关主体的使用和转授权。再分发时请保留版权声明和许可条款。

## 从源码启动

Windows 双击项目根目录的 `start.cmd`，或在 PowerShell 运行以下命令。打开 <http://127.0.0.1:8787/>。保持终端运行，按 Ctrl+C 退出。

```powershell
.\start.cmd
```

脚本优先使用已有产物。首次从源码构建或更新代码后，需要稳定版 Rust、C/C++ 编译工具、Node.js 22+ 和 pnpm 10.28.2。在项目根目录执行以下命令。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo build --locked --bin libraport
cargo run --locked -- doctor --json
cargo run --locked -- serve
```

`doctor` 检查 SQLite、端口、已保存的上游和三家 CLI 版本。CLI 登录状态和账号额度由厂商客户端管理。首次运行显示 `initialized: false`，启动 `serve` 后创建本地数据。

### Docker

在根目录运行 `docker build -t libraport:0.5.0 .`。Linux 可用 `docker run --rm --network host -v libraport-data:/data libraport:0.5.0`。服务只监听回环地址。容器内的工作区需另行挂载并允许 UID 10001 写入。

## 配置席位

1. 进入「就绪度与连接」。选择 `openai` 或 `anthropic`，填写通道名、包含版本的 API 基址、模型 ID、密钥和每百万 Token 估价。OpenRouter 使用 `openai` 和 `https://openrouter.ai/api/v1`。可先点厂商预设，按账户修改基址和模型。保存时分页查询 `/models`。目录返回 404、405、501 或缺少部署 ID 时，探测会调用真实模型，最多请求 1 个输出 Token，向量端点使用 `OK`。保存、绑定和手动探测时均可能产生上游费用。相同通道名更新配置。地址变更时重新填写密钥。
2. 在「席位绑定」选择 Judge，点击刚保存的 API 通道，再点「确认并切换」。同一 API 可以绑定多个席位。多个通道按点击顺序尝试。
3. 安装并登录官方 CLI 后，点「一键探测」。逐个创建 `cli` 通道，模型栏分别填写 `gemini`、`codex`、`claude`，路径留空自动查找，或填写对应可执行文件的绝对路径。建议分别绑定 Planner、Executor、Specialist。可把已有 API 选作备用。
4. 返回作战室，在任务下方填写目标项目绝对路径。使用 CLI 只读席位时选择已有提交的 Git 工作区，枢衡会对比执行前后的状态和差异。需要实际修改文件时，给主刀席位绑定有写入能力的 CLI。API 通道返回文本方案。外部 MCP 客户端自行遵守工单的写入权限。
5. 输入任务，例如「定位设置页在窄屏下的溢出，修复后只验证这条路径」。插话框开头可用 `@Planner`、`@Judge`、`@Executor` 或 `@Specialist` 加空格指定席位。运行时可拟写下一条任务、插话、暂停、会诊、停止或移交写锁。插话会中断当前调用并带上补充指令重新进入该阶段。

默认任务时限 900 秒，最多会诊 3 轮。达到上限后查看 `NeedsHuman` 诊断卡。MCP `dispatch_task` 可传入 `seconds`、`max_hops`、`budget` 和 `writer`。预算默认为 2，按通道填写的统一货币估价计算。估价为零时该调用计零。CLI 订阅及外部 MCP 客户端的实际费用由对应账户结算。

## 隔离执行与检查差异

在作战室填写已有提交的 Git 仓库绝对路径，勾选「隔离工作树」。MCP 调用 `dispatch_task` 时可传 `{"text":"调整标题","workspace":"D:/Projects/demo","isolate":true}`。默认直接使用指定工作区。隔离时从当前 HEAD 创建 detached 工作树，路径为数据目录下的 `worktrees/<thread_id>`，只带入已提交内容。CLI 席位在隔离目录执行。MCP 席位按工单中的 `workspace` 和 `write` 操作。

任务到达 `Done` 或 `NeedsHuman` 后，展开 Git diff 查看状态和补丁。预览最多显示 64 KiB 差异，完整补丁上限 16 MiB。点「应用补丁到主工作区」会核对补丁与快照、获取写锁并执行 `git apply --check`，成功后应用到工作区并清理工作树。发生冲突时保留隔离副本。点「丢弃并移除工作树」有 15 秒可撤销。停止任务或重启服务会清理托管工作树，请在重启前处理需要保留的改动。

按 `Ctrl+K` 或 `Cmd+K` 搜索会话、切换页面或执行探测。Enter 选择首项，Esc 关闭。交接单和 Git 差异都可以折叠。

## 在 VeraFolio · 知隅中使用

在枢衡「虚拟密钥」填写消费方、允许模型、RPM、日预算、请求次数并签发，立即复制仅显示一次的完整密钥。在知隅的模型服务设置中添加 OpenAI 兼容服务。

| 字段 | 填写内容 |
| --- | --- |
| Base URL | `http://127.0.0.1:8787/v1` |
| API Key | 刚签发的 `vk_lp_` 开头的完整密钥 |
| 聊天模型 | `libraport/auto`、`libraport/judge` 或模型目录里的具体 ID |
| 向量模型 | 上游实际支持的 Embedding 模型 ID |

`libraport/auto` 依次尝试 API 通道。`libraport/judge`、`libraport/planner`、`libraport/executor` 和 `libraport/specialist` 按席位绑定顺序调用 API。也可以在「就绪度与连接」的「模型别名」输入 `team/coding`，按顺序选择通道，确认后用别名请求各通道的默认模型。指定具体模型 ID 时只尝试声明支持该 ID 的通道。

## Claude Code 与 Codex

先在控制台创建 API 通道、设置路由并签发 VirtualKey。下面的 PowerShell 示例假设允许列表包含 `libraport/auto`，每个客户端可单独签发。请在客户端所在终端设置，枢衡本身使用保存的上游配置。

```powershell
$env:ANTHROPIC_BASE_URL = 'http://127.0.0.1:8787'
$env:ANTHROPIC_API_KEY = Read-Host 'Claude Code VirtualKey'
claude --model libraport/auto
```

```powershell
$env:OPENAI_BASE_URL = 'http://127.0.0.1:8787/v1'
$env:OPENAI_API_KEY = Read-Host 'Codex VirtualKey'
codex -c 'model_provider="libraport"' -c 'model_providers.libraport.name="LibraPort"' -c 'model_providers.libraport.base_url="http://127.0.0.1:8787/v1"' -c 'model_providers.libraport.env_key="OPENAI_API_KEY"' -c 'model_providers.libraport.wire_api="responses"' -m libraport/auto
```

`GET /v1/models` 和 `POST /v1/chat/completions`、`/v1/messages`、`/v1/responses`、`/v1/embeddings` 接受 `Authorization: Bearer <VirtualKey>` 或 `x-api-key: <VirtualKey>`，共用限额、账本及模型允许列表。每次成功鉴权会占用一次请求额度。Messages 与 Responses 支持文本、图片、函数调用与工具结果。跨协议调用请携带对话历史和工具结果。流式响应在首个有效内容前允许切备，后续每次读取的空闲上限为 30 秒。

## 接入 MCP

先启动 `serve`，再到「就绪度与连接」的「客户端接入」复制带本机绝对路径的配置。Claude Desktop、Claude Code、Gemini CLI 和 Antigravity 将 `libraport` 合入现有 `mcpServers`。Codex 使用 TOML 片段。以下示例假设已把二进制所在目录加入 PATH。

```json
{
  "mcpServers": {
    "libraport": { "command": "libraport", "args": ["mcp"] }
  }
}
```

```toml
[mcp_servers.libraport]
command = "libraport"
args = ["mcp"]
```

支持 Streamable HTTP 的客户端可直接连接 `http://127.0.0.1:8787/mcp`。`libraport mcp` 通过 stdio 桥接同一个服务。服务仅监听回环地址，本机控制面和 MCP 共享当前用户的信任边界。

- `thread_list` 列出会话，`thread_read` 传入 `thread` 读取时间线，`thread_post` 传入 `thread` 和 `text` 插话。
- `dispatch_task` 传入 `text` 和 `workspace` 发起任务。`consult_specialist` 传入 `thread` 和 `text` 请求会诊。`lease_status` 列出写租约。
- 客户端初始化后 10 分钟内，在控制台新建 `mcp` 通道，模型栏填写初始化时的 `clientInfo.name` 并绑定席位。调用 `pending_consultations` 获取 `thread` 和 `pending`，以 `thread_post` 传入 `thread`、`client`、`ticket`、`action: "claim"` 认领。完成后将 `action` 改为 `reply` 并加上 `text` 回复。工单等待时间为 90 秒。

## 数据与诊断

`LIBRAPORT_BIND` 默认 `127.0.0.1:8787`，服务和 stdio 桥使用同一回环地址。`LIBRAPORT_DATA_DIR` 默认 `.libraport/`。兼容旧变量 `LIBRAPORT_PORT`、`LIBRAPORT_HOME`。`LIBRAPORT_WEB` 指向静态产物。设置 `LIBRAPORT_ADMIN_TOKEN` 后，控制台需要输入令牌，刷新后重新输入。HTTP MCP 和管理 API 使用 `Authorization: Bearer <管理员令牌>`。stdio 客户端启动桥时须继承同一令牌。

默认生成本地密钥文件，Windows 使用当前账户的 DPAPI 保护，Unix 使用 0600 权限。也可在首次启动前设置至少 32 字节的随机 `LIBRAPORT_MASTER_KEY`，后续保持相同来源与值。备份数据库时保留对应的密钥材料。

会话正文仅在进程内保留，SQLite WAL 按序追加阶段、发言类型、交接、工单、写锁和计费事件。启动回放全部会话元数据，保留每个会话最近 256 条非流式记录供查看。进程中断时，重启释放旧租约并追加中断和 `NeedsHuman` 事件。清空会话追加墓碑，审计元数据保留。

虚拟密钥允许列表匹配请求中的模型 ID 或路由别名，留空允许全部。RPM 使用滚动 60 秒，日预算按 UTC 自然日结算，0 表示不限。同一密钥可并发调用。内存锁内检查已结算费用和在途预留，剩余额度不足时返回 429。请求结束后按实际用量结算并释放预留。估算偏低时最终费用可能超过预算。账本每 25 ms 或 64 项批量提交，正常退出会排空队列。强杀进程可能丢失未提交的次数与费用。账本每 25 ms 或 64 项批量提交，正常退出会排空队列。强杀进程可能丢失未提交的次数与费用。账本每 25 ms 或 64 项批量提交，正常退出会排空队列。强杀进程可能丢失未提交的次数与费用。按通道每百万 Token 的美元价格计费，缺少 usage 时网关按请求与响应每四字节一个 Token 估算，含流式协议开销。

按密钥开启「采样请求正文 5 分钟」后，展开「虚拟密钥」里的「有效采样」查看正文和剩余秒数，最近 50 条各显示前 16384 个字符。样本暂存于 SQLite 的 `samples` 表，服务运行期间自动清理，到期后重新启动也会清理。「吊销」「删除」「清空会话」显示影响范围，15 秒内可以撤销。

如需本地模拟，在独立终端运行 `cargo run --example chaos`，在控制台添加 OpenAI 兼容通道，地址 `http://127.0.0.1:18789/v1`，模型 `mock`，密钥 `dummy`。将四席绑定到该通道即可查看模拟接力。示例返回固定内容，适合核对接力和流式显示。

## Windows 11 三分钟冒烟检查

使用已有构建，在项目根目录打开 PowerShell。下列联调使用临时目录和本地 Chaos 上游。先确认 18787 和 18789 端口空闲。

1. 第一分钟核对版本与 v0.5.0 定向检查。

```powershell
.\target\debug\libraport.exe
cargo test --locked v05_
$env:LIBRAPORT_DATA_DIR = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$env:LIBRAPORT_BIND = '127.0.0.1:18787'
.\target\debug\libraport.exe doctor --json
```

2. 第二分钟启动服务和模拟上游，打开就绪度页。

```powershell
cargo build --locked --example chaos
$chaos = Start-Process .\target\debug\examples\chaos.exe -PassThru
$hub = Start-Process .\target\debug\libraport.exe -ArgumentList serve -PassThru
Start-Sleep -Seconds 1
Start-Process 'http://127.0.0.1:18787/switchboard'
```

3. 第三分钟在同一终端探测并保存模拟通道，验证模型目录、Messages、Responses 和 MCP。预期看到 `mock`、模拟文本、`response.completed` 和工具列表。

```powershell
$base = 'http://127.0.0.1:18787'
$admin = @{'x-libraport'='console'}
if ($env:LIBRAPORT_ADMIN_TOKEN) { $admin.Authorization = "Bearer $env:LIBRAPORT_ADMIN_TOKEN" }
function Invoke-Hub($op, $data) {
  Invoke-RestMethod "$base/api/admin/$op" -Method Post -Headers $admin -ContentType application/json -Body ($data | ConvertTo-Json -Depth 6)
}
Invoke-Hub save @{name='Chaos';kind='openai';url='http://127.0.0.1:18789/v1';model='mock';key='dummy'} | Out-Null
$vk = Invoke-Hub issue @{consumer='smoke';quota=3;models=@('mock')}
$auth = @{Authorization="Bearer $($vk.key)"}
(Invoke-RestMethod "$base/v1/models" -Headers $auth).data.id
$body = @{model='mock';messages=@(@{role='user';content='ping'});max_tokens=32} | ConvertTo-Json -Depth 6
(Invoke-RestMethod "$base/v1/messages" -Headers @{'x-api-key'=$vk.key} -Method Post -ContentType application/json -Body $body).content.text
$stream = @{model='mock';input='ping';stream=$true} | ConvertTo-Json
(Invoke-WebRequest -UseBasicParsing "$base/v1/responses" -Headers $auth -Method Post -ContentType application/json -Body $stream).Content -split '[\r\n]+' | Where-Object { $_ -eq 'event: response.completed' }
'{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | .\target\debug\libraport.exe mcp
Stop-Process -Id $hub.Id,$chaos.Id
```
