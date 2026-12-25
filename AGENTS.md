# LibraPort · 枢衡

## 先完成，再完美
先跑通 v0.1.0 主流程，验证关键风险，达到验收标准即交付。Ponytail full 纪律要求最小完整改动，优先标准库和已有底座，禁止单实现空接口及闲置配置。延后扩展用一行 shortcut: 当前限制, 何时升级 记录。文档和界面禁用破折号连接腔与 docs/agents/prose-exclusions.txt 中的套话。VeraFolio 只读。docs/assets/brand 中的定稿只能复制到 web/public，严禁覆盖、重绘。

## 双面防御

- 系统边界零信任。生产 Rust 处理 HTTP、SSE、CLI 双流、MCP、SQLite、密码、路径和文件时禁用 unwrap() 与 expect()。验证所有外部数据，限制单帧及总量，跨块拼接 UTF-8，隔离坏 JSON 和截断流。
- Windows 所有 CLI 进程启动即归入设置 JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE 的 Job Object。单调硬超时、停止、断连 Drop/Abort 和退出都必须回收整棵树，包括 PowerShell 与 Node。下游断开立即取消 HTTP 上游。
- reqwest 固定 redirect::Policy::none()。AES-256-GCM 信封加密上游凭据，API 和日志禁止明文回显。vk_lp_ 虚拟密钥仅存 SHA-256。所有上游和通道 Probe-before-Save，失败保留原配置。SQLite 开启 WAL、busy_timeout、外键。账本、配额和写租约使用原子事务。
- 默认只记录请求和协作元数据，包括耗时、TTFT、TPOT、Token、估算费用、命中通道、切换次数和状态码。原始 Prompt 仅允许按指定 VirtualKey 显式限时采样，到期自动清除。
- 禁止界面防御性锁死。流式回复和接力期间任务框与插话框始终可编辑，可拟稿、补充、暂停和接管。缺裁判或通道时点击直接引导配置，禁止静默禁用。保存或切换时确认外部目标一次，禁止每次发送或流转重复拦截及免责套话。

## 预防过度测试

先判断风险，只做最少增量测试。未经用户明确要求严禁全量或拆批变相跑全套，子任务、合并、打包同样遵守。局部 Rust 验证足够时不构建前端或跑浏览器。覆盖关键风险即停，只有相关变更、失败、明确缺口才针对性复测。所有自动化仅使用内置确定性模拟 CLI 或 Chaos 假上游，严禁消耗商业额度。深模块保持窄接口，只在以下五条接缝测试，禁止测试私有辅助和透传包装。

1. ProtocolAndBriefCodec 纯内存处理厂商方言、SSE 半字符、跨帧 think、Usage、三家 CLI JSONL 到 AgentEvent、ExecutionBrief 和 ConsultationBrief 编解码与裁剪。
2. JudgeOrchestrator 纯状态和端口驱动 Triaging、Planning、Executing、Consulting、Reviewing、Done、NeedsHuman，验证 WorkspaceWriteLease 互斥移交、连续两次失败或重复错误会诊、三轮熔断、插话接管。
3. CliWorkerHost 与 ProxyTransport 用模拟进程树和 Chaos 验证取消超时回收、SSE 即时泵送、禁重定向、首包前切备及 60/300/900 秒冷却。400/413/415/422 不计健康失败。
4. HubVault 与 IngressServer 验证凭据密封、探测失败保留原值、哈希鉴权和配额、事件与成本账本事务、/v1 与 MCP 读写闭环。
5. WarRoomConsoleUI 在 1440×900 三栏和 360×800 单列核对实时接力、折叠交接、可编辑和插话移交、探测与复制配置、签发与吊销撤销、明暗和中英切换。

## 跨平台生命周期

Windows 与 Unix 使用独立 cfg 分支。Unix 创建独立进程组，在超时、取消、退出和 Drop 时回收全组。禁止拼接 shell 命令，任务走 stdin。主密钥从 LIBRAPORT_MASTER_KEY 派生或使用权限受限的本地密钥文件。CI 仅检查 Windows、Linux 和 macOS 编译。

## 真实闭环与领域事件

先读 GLOSSARY.md，按领域词汇命名。零配置进入可操作的就绪度引导。分诊、蒸馏、看门狗、租约和首 Token 前容灾由运行时驱动，禁止占位模板冒充执行。厂商兼容覆盖 Ark、o 系列、GPT-5、目录分页和跨帧 thinking。虚拟密钥约束消费方、模型、RPM 和每日预算。

每次发言、交接、会诊、签发及释放租约、计费只追加 SQLite 事件。写入事件与更新投影同事务，启动按序回放，崩溃中断另记事件。清空会话追加墓碑。用户正文只留内存，持久化状态、摘要类型与计量。控制面遵守 LIBRAPORT_ADMIN_TOKEN。

## 开发者控制台

以实时指标、键盘操作和接力泳道为中心。默认深色，控件 6 至 10px，数值等宽。按 DESIGN.md 在运行产物核对双尺寸双主题截图、长流固定状态栏、指标完整性和历史返回。跨平台模拟 CLI 及进程内 Chaos 服务覆盖相关接缝。
