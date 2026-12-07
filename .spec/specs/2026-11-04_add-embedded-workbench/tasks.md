# Nodu 开发任务

- [x] 协议与工作台入口
  - id: task-01
  - boundary: common/nodu-workbench.ts、browser/nodu-workbench*、现有服务和前端注册
  - verify: TypeScript 编译、集成桥接测试、真实 browser/Electron 八面板入口，结果见 RESULTS.md

- [x] ST-LINK 在线调试
  - id: task-02
  - boundary: node/nodu-debug*、browser/nodu-debug*、共同服务调试锁
  - verify: GDB/MI协议、生命周期/取消与共享租约测试，Windows真实GDB和进程树取消，F103只读识别。匹配固件后的停核会话按用户要求列入 manual-todo.md

- [x] Keil 工程导入
  - id: task-03
  - boundary: node/nodu-keil-import*、browser/nodu-keil-import*
  - verify: XML解析、路径/选项映射、事务导入测试，真实UI导入与Mac/Windows实际GCC构建

- [x] 外设与接线管理
  - id: task-04
  - boundary: node/nodu-peripheral*、browser/nodu-peripheral*、组件资源
  - verify: 资源冲突、事务生成/更新、真实UI应用，F103/F407组件全集和五类模块测试副本共12个实际GCC构建

- [x] 实板故障诊断软件与现场待办
  - id: task-05
  - boundary: 调试现场、诊断模块、串口图表及AI上下文
  - verify: 故障快照、串口代次/超时/异常统计、模块恢复与AI草稿上下文回归，真实UI缺少串口时拒绝采集。物理信号验证列入 manual-todo.md

- [x] 多构建配置
  - id: task-06
  - boundary: node/nodu-build-profiles*、工程构建配置入口
  - verify: 配置切换、批量构建、取消/失败/并发编辑恢复测试，真实UI经Keil门禁完成GCC批量编译

- [x] 客户交付向导
  - id: task-07
  - boundary: node/nodu-delivery*、导出入口
  - verify: 独立目录GCC重编译、固件/报告/接线打包，Windows新增外设后交付通过AC5/AC6实编且无警告，原工程字节保护及失败清理通过

- [x] 工具包管理中心
  - id: task-08
  - boundary: node/nodu-toolkit-manager*、现有工具包选择入口
  - verify: 摘要校验、安装、修复、版本切换与回退、双客户端和损坏缓存冷启动恢复测试，真实UI完整性校验

- [x] OneNET/MQTT 联调软件与只读实云验收
  - id: task-09
  - boundary: node/nodu-cloud*、browser/nodu-cloud*
  - verify: HTTP/MQTT协议测试、物模型校验、回执/新鲜状态关联及取消回归。实际OneNET只读查询HTTP200/code0/45字段通过，真实控制及独立MQTT设备列入 manual-todo.md

- [x] 集成验收
  - id: task-10
  - boundary: 本次相关源码与任务文档
  - verify: 完整Node回归1178通过/0失败/5环境跳过，Rust Mac54/Windows49通过，TypeScript与许可证检查、真实UI与Electron开发版入口，结果和现场边界见 RESULTS.md

## 收尾修复
- [x] 校验 ELF 实际加载地址与 BIN 烧写地址一致
  - id: task-11
  - boundary: Keil 导入、多配置链接覆盖、native build.rs 产物验证及相关回归
  - verify: Rust 54项、F103/F407真实08004000偏移反例、默认起点与缩短容量正例、历史产物重验
