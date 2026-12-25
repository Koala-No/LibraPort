# 枢衡领域词汇

**SharedThread（共享会话室）** 按事件序号连接用户、裁判和工作席。AgentEvent 表示一次进度、内容或工具结果。

**RoleSeat（席位）** Judge 分诊并验收，Planner 只读决策，Executor 默认持写锁，Specialist 默认只读会诊，接管后可主刀。

**ChannelBinding（通道绑定）** 席位按顺序尝试 CliChannel、McpSessionChannel 或 GatewayApiChannel。裁判只用 API。

**HandoffBrief（交接单）** ExecutionBrief 给出目标、步骤和验收条件。ConsultationBrief 归纳错误、差异、尝试和问题。一次会诊计一跳。

**WorkspaceWriteLease（工作区写租约）** 同一工作区最多一个写者。NeedsHuman 表示自动接力已停止，等待人工处理。

**VirtualKey（虚拟密钥）** 客户端访问 L1 的凭证。RequestLedger 记录一次请求，AttemptSpan 记录其中一次上游尝试。

**Upstream（上游）** 厂商 HTTP 服务地址。**Account（账户）** 访问上游的密封凭据。**Channel（通道）** 具名调用目标，API 类型组合一个上游、账户和默认模型。Provider 仅用于描述厂商。

**Event（事件）** SQLite 中按序追加的领域事实。投影从事实重建，进程中断后保留最后阶段，追加中断事件并释放失效租约。**Consumer（消费方）** 虚拟密钥的用量归属。RPM 使用滚动 60 秒，日预算按 UTC 归集。

**RouteAlias（路由别名）** 将模型名映射到有顺序的 API 通道。VirtualKey 按请求中的别名校验，通道按各自的默认模型执行。

**IsolatedWorktree（隔离工作树）** 从目标仓库 HEAD 创建的临时 Git 工作树。写席只在该目录执行，完成后由用户决定将补丁应用到主工作区或丢弃。
