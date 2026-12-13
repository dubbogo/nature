# Mate 文档

本目录是 Mate 项目文档的单一存放位置。

## 目录结构

```
docs/
├── README.md        # 本索引
├── MIGRATION.md     # 上游代码迁入记录（来源仓库、SHA、差异白名单）
└── rfcs/            # 重大设计提案（Request for Comments）
    ├── README.md    # RFC 流程与规则
    ├── 0000_example.md  # RFC 模板
    ├── 0010_*.md    # 已提交的设计 RFC
    └── 19-*.md      # 已提交的设计 RFC
```

## 阅读顺序

1. [仓库 README](../README.md) —— 项目定位、架构、一期范围与路线图。
2. [RFC 流程](rfcs/README.md) —— 什么时候必须写 RFC、怎么写、怎么评审。
3. [RFC 0010 · Rust Agent Harness 总体设计](rfcs/0010_rust_agent_harness.md) —— 项目的总体设计记录。
4. [RFC 19 · Codex App Server stdio 适配层（实验性）](rfcs/19-codex-app-server-adapter.md) —— 首个执行引擎的传输层切片。
5. [上游代码迁入记录](MIGRATION.md) —— `pc-mate/` 从哪来、和来源差在哪、怎么复核。

## 文档规则

- RFC 描述**设计意图**，不是已发布行为或实现进度；已实现能力以源码为准。
- 重大功能在实现前必须先有 RFC，详见 [RFC 流程](rfcs/README.md)。
- 本仓库是公开仓库，文档内容必须对外部读者可读：不写客户/合作方名称，不链需内网鉴权的文档，引用一律用公开 GitHub issue / PR / RFC / 上游文档。
- 提交文档改动时同步更新本索引。
