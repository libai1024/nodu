# 模块所有权

## debug
Goal 实现可用 ST-LINK/GDB MI 调试控制、变量栈内存、SVD和故障快照。
Scope 新建 node/nodu-debug*.ts、browser/nodu-debug*.tsx、test/workbench-debug*.cjs，共同服务 resources/embedded-core/service.cjs 与 client.cjs 的调试互斥扩展。
Excluded 公共协议、后端总路由、其他功能、真实凭证和业务固件。
Output 实现与最短集成说明。
Verification MI解析与模拟进程集成测试、编译、可用工具真实只读探针。

## import
Goal 完成可审阅的 Keil Target 导入并生成可构建的受支持工程。
Scope 新建 node/nodu-keil-import*.ts、browser/nodu-keil-import*.tsx、test/workbench-keil-import*.cjs。
Excluded 现有Keil生成器、公共协议、后端总路由、共享服务、业务原工程。
Output 后台服务与面板、实际构建证据。
Verification XML/配置映射、路径、原文件保护、失败原子性和实际工程副本编译。

## peripherals
Goal 实现版本化外设组件和实际接线、资源冲突以及单模块测试代码。
Scope 新建 node/nodu-peripheral*.ts、browser/nodu-peripheral*.tsx、common/nodu-peripheral*.ts、resources/peripherals、test/workbench-peripheral*.cjs。
Excluded 共享路由和现有客户工程、公共协议、其它模块。
Output 驱动生成/更新、实际接线存储、组件测试与集成说明。
Verification 冲突检查、更新保留用户修改、生成代码实际F103/F407编译。

## root
Goal 集成上述模块，实现构建配置、诊断曲线/AI、交付、工具包和云端工作台，独立验收全部。
Scope 公共协议、工作台容器、服务路由、其余上述文件。
Verification TypeScript/Node/实际构建/UI/硬件闭环。

## cloud
Goal 完成 OneNET/MQTT 联调面板，包含私有配置、物模型、查询、下发与回执/新鲜状态回读、MQTT独立测试身份及消息观察。
Scope 新建 node/nodu-cloud*.ts、browser/nodu-cloud*.tsx、common/nodu-cloud*.ts、test/workbench-cloud*.cjs。
Excluded 公共协议、后端总路由、真实设备或真实云写操作、已有业务固件和凭据内容。
Output CloudController及CloudPane与动作allowlist、协议测试和可复现回执证明。
Verification token/物模型校验/HTTP与MQTT可注入传输的集成测试、编译，真实平台或实物待确认记入人工待办。

## service-review
Goal 独立复核并修复多构建配置、交付、工具包与运行采集服务，补足行为测试与真实编译验收。
Scope node/nodu-build-profiles.ts、nodu-delivery.ts、nodu-toolkit-manager.ts、nodu-telemetry.ts、nodu-workbench-files.ts，以及新增test/workbench-{profiles,delivery,toolkits,telemetry}.cjs。
Excluded 后端总路由、shared service、工作台容器和其他代理模块。
Output 发现问题的修复、真实测试结果、必要主集成改动建议。
Verification 类型编译、异常/取消/并发/路径回归、真实GCC交付和配置编译。

## integration-review
Goal 独立检查共同服务工具包切换、调试租约及工作台权限/取消的集成，添加双客户端行为回归。
Scope 新建 test/workbench-integration*.cjs，原调试模块可修复。只读检查共同服务和工作台总路由，变更建议由主代理落地。
Excluded 共同服务/根服务/公共协议/工作台UI的直接编辑。
Output 可执行集成测试、通过或失败证据、风险定位。
Verification 真实共同服务子进程与双Client，工具包切换/维护/活动工作拒绝/断线释放、正常RPC入口。

## windows-acceptance
Goal 核对新增开发工作台的Windows实际可运行性，在已有授权测试主机可达时完成软件构建与后端验收。
Scope 只读已有SSH主机配置/项目验收记录、临时验证目录与本任务evidence；新增针对性验收脚本。生产代码修复建议交主代理。
Excluded 原业务工程、真实硬件写入、密钥输出、现有安装器或部署目录覆盖。
Output Windows可达性、软件编译/导入/取消路径证据或确切外部待办。
Verification 真实Windows进程输出，无法连接时记录具体失败和本地跨平台覆盖。

## flash-layout-review
Goal 修复新导入/配置入口发现的ELF加载地址与固定BIN烧写地址不一致，阻止偏移产物进入可烧写状态。
Scope node/nodu-keil-import.ts、node/nodu-build-profiles.ts、browser/nodu-workbench-panes.tsx中仅链接脚本字段、对应workbench测试、native/crates/nodu-embedded/src/build.rs。
Excluded 设备操作实现、客户固件/板卡、其他工作台界面。
Output 入口阻断、历史配置可停用、native产物校验和针对性真实GCC回归。
Verification 默认Flash起点与缩短容量正例、IROM/scatter偏移反例、ELF最低加载地址反例、正常F103/F407编译。

## live-cloud-readonly
Goal 使用已有智慧教室本机产品HTTP配置验收新CloudController的真实只读查询。
Scope 既有onenet配置文件只读、本机私有临时目录和脱敏测试摘要。
Excluded 真实属性下发、真实MQTT会话、设备动作、凭据值输出或写入源码/证据。
Output HTTP与平台结果、字段数量和时间语义，不包含设备身份、属性值或密钥。
Verification 真实CloudController.query官方HTTPS调用，临时私有配置随后清理。

## delivery-keil-final
Goal 修复外设更新后直接交付时Keil文件列表过期的问题，交付副本沿用既有Keil兼容性约定。
Scope node/nodu-delivery.ts、test/workbench-delivery.cjs，原生成器/实编服务只复用。
Excluded 原工程、其他模块、实际设备、共享服务。
Output 交付暂存目录从实际compile_commands重新维护Keil，记录兼容检查与本机实编状态；历史导入工程继续按归档语义处理。
Verification 新增外设源码后直接交付，生成Keil包含新文件，失败不发布，独立GCC重建，Windows可用时AC5/AC6实编。
