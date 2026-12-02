# Texzi Issue 分流

## 版本规则
以维护者当前正在测试的发布版本为基准，例如 v0.4.0 的下一补丁是 v0.4.1。

1. 阻塞性缺陷必须放进下一补丁，标记 `bug` 和 `priority:blocker`。写清受阻的动作、数据风险或无法继续验收的原因，不用该标签催普通改进。
2. 属于当前发布线方向的功能放下一补丁。v0.4 的方向是 CLI 和单根工作区。
3. 超出当前发布线的功能放最匹配的未来里程碑。v0.5 为复杂文本处理与主题，v0.6 为移动端与自动更新，v0.7 目前仅探索插件。未来线同类工作较多时，可另建补丁里程碑，例如 v0.5.1。不要把仍需验收的旧里程碑事项批量改期。
4. 先查开放和历史 issue。重复反馈优先更新原 issue 的复现或验收；若有独立范围、责任或验收，开子 issue 并关联父项。不要把已定稿的要求写成 A 换成 B 的讨论记录。

## 标签
- 类型：`bug` / `enhancement`；文档用 `documentation`。已有公共协作标签保留。
- 领域：`area:markdown`、`area:editor`、`area:files`、`area:workspace`、`area:search`、`area:cli`、`area:appearance`、`area:distribution`、`area:mobile`、`area:extensions`。选能实际帮助分工的最少集合。
- `priority:blocker` 标阻塞；`needs-design` 表示动手前先定设计或范围；`accessibility` 标体验障碍，不作为通用 UI 标签。

## Agent 交接
写短标题、已观测事实或目标、最小复现/范围和可观察的验收项。版本、模式、关键路径与样本只写必要信息；公开 issue 仅贴可公开的脱敏证据。未复现或未外测要注明，不把上游测试或提案写成实测。
