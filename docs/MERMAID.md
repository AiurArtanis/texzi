# 在 Texzi 里预览 Mermaid 图表

用 Texzi 打开这份 Markdown 文件，切到**富文本**。每段代码下面都会显示一张图，预览无需联网。如果只看见代码，请在设置中搜索并开启「Mermaid 图表预览」。

## 流程图 · 一篇笔记怎样发布

从左往右读，箭头表示下一步。

```mermaid
flowchart LR
  A[整理草稿]:::draft --> B[核对内容]
  B --> C[发布笔记]
  classDef draft fill:#123abc,color:#ffffff,stroke:#090970,stroke-width:2px,stroke-dasharray:5 3
```

试着把「核对内容」改成「请人审阅」。单击图表先选中它，再按 `Enter`、双击，或点图表上方的「编辑源码」，代码会在原处展开，图表留在下面。改掉这四个字，看看中间的方框是否更新，然后按 `Esc` 收起。图表的大小用滚轮和下方的按钮调整。

## 时序图 · 读者发现了错字

从上往下读，每条箭头都从发消息的人指向收消息的人。

```mermaid
sequenceDiagram
  读者->>编辑: 提交勘误
  编辑->>读者: 已修正错字
```

## 思维导图 · 下一篇写什么

每多缩进两格，就给上一个主题加一层分支。

```mermaid
mindmap
  周末游记
    路线
      河边步道
      老街
    照片
      日落
      夜市
```

把指针移到想看清的地方，滚动滚轮缩放，按住鼠标左键拖动图表。点图表下方的「适应窗口」恢复原来的大小，全屏时双击也可以。点「全屏」放大查看，按 `Esc` 退出全屏。

## 类图 · 文章和作者

```mermaid
classDiagram
  class Article {
    +int id
    +publish()
  }
  Author --> Article : 撰写
```

## 状态图 · 从草稿到发布

```mermaid
stateDiagram-v2
  [*] --> Draft
  Draft --> Published : 发布
  Published --> [*]
```

## 甘特图 · 编排工作

```mermaid
gantt
  dateFormat YYYY-MM-DD
  section 编辑
    初稿 :a, 2026-01-01, 1d
    校对 :b, after a, 2d
```

## 饼图 · 稿件进度

```mermaid
pie
  "待校对" : 1
  "已发布" : 3
```

## 用户旅程图 · 读者体验

```mermaid
journey
  section 阅读
    找到文章: 4: 读者
  section 分享
    收藏文章: 5: 读者
```

## C4 图 · 阅读系统

```mermaid
C4Context
  Person(reader,"读者")
  System(library,"文章库")
  Rel(reader,library,"查阅")
```

上面用的是系统上下文图（`C4Context`）。也可以用 `C4Container`、`C4Component`、`C4Dynamic` 和 `C4Deployment` 查看容器、组件、动态关系和部署结构。

## 字色与线条

第一张图的 `classDef draft` 给草稿框指定了蓝底白字和虚线。可以把 `fill:#123abc` 改成 `fill:#fed421`，观察预览怎样调整浅底上的文字。预览只使用已解析的不透明纯色（`fill`、`stroke`、`color`），以及范围内的线宽（`stroke-width` 为 1.25 到 6）和虚线（`stroke-dasharray` 由 1 到 8 个数构成，每个数在 1 到 16 之间）。超出范围时使用主题样式。系统高对比度下会忽略作者样式。

文字与底色的对比度低于 4.5∶1，或关键线条与底色的对比度低于 3∶1 时，预览会调整颜色。原文中的色值保持不变。图例和引线只供阅读，饼图中的小项可对照图例查看。短图初次适应时最多放大到 125%，仍可手动放大。

## 如果图表没有显示

Texzi 的离线预览支持上面九类图的常用写法，部分 Mermaid 语法无法显示。遇到报错时，源码仍会保留。请按提示检查首行的图表类型、缩进和结尾的三个反引号。图里不要放脚本、可点击的链接或外部图片。

空行和单独一行的 `%%` 注释不占语句额度，但仍占用代码块的 16 KiB 上限。若图表过大，请把不同阶段分开画。

标签里的半角括号可能被当成图形标记。遇到这类报错，回到源码，用英文双引号包住标签文字，保留外层的形状标记。

- 方框可写成 `A["整理(初稿)"]`。
- 子图标题可写成 `subgraph S ["归档(本周)"]`，子图末尾仍需单独一行 `end`。
- 圆角框可写成 `B("(已核)交稿")`。
