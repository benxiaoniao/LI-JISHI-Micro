# 砾（LI）VS Code 扩展

`editors/vscode` 是砾语言的**编辑器外壳**：语法高亮、运行与调试（多断点 / 条件断点 / 任务过滤）由扩展直接完成；
**诊断、补全、跳转到定义、格式化统一由 `micc lsp` 提供**，扩展只做 LSP 客户端（`src/lsp.ts`，无额外 npm 依赖）。
有断点时，调试走标准 DAP：扩展启动 `micc dap`（`src/dap.ts`），适配器再驱动 `jmrun --dbg --事件流`。
它不参与编译器、运行时和固件构建：扩展卸载或启动失败，`tools\*.ps1` 与 `micc` 的命令行工作流完全不受影响。

- 语言 ID：`li`，文件后缀 `.jsh`，TextMate scope：`source.li`
- `micc` 仍是唯一的编译入口，`jmrun` 仍是唯一的运行入口；扩展不会自己解析语法或字节码

---

## 1. 安装

### 1.1 本地打包 `.vsix`

进入扩展目录（从仓库根目录开始）：

```powershell
cd editors\vscode
npm install
npm run compile
# vsce 不会自动建目录，先建 dist
New-Item -ItemType Directory -Force dist | Out-Null
npx --yes @vscode/vsce package --out dist\li-vscode-0.1.0.vsix
```

`npx` 首次运行需要联网下载 `@vscode/vsce`。
产物在 `editors\vscode\dist\li-vscode-0.1.0.vsix`。

### 1.2 安装到 VS Code

回到仓库根目录后执行（仍在 `editors\vscode` 则把路径换成 `dist\li-vscode-0.1.0.vsix`）：

```powershell
code --install-extension editors\vscode\dist\li-vscode-0.1.0.vsix
```

或在 VS Code 里「扩展 → `...` → 从 VSIX 安装」，选同一个文件。安装后重载窗口，打开任意 `.jsh` 即可生效。

> 仅本地使用，不需要发布到扩展市场；`publisher` 字段只是 vsce 的必填项。

---

## 2. 使用

### 2.1 语法高亮

| 类别 | 示例 |
|---|---|
| 关键字 | `令 如果 否则如果 否则 当 循环 次 遍历 在 中断 继续 返回 函数 导入` |
| 类与异常 | `类 新建 本 尝试 捕获 确保 抛出`（已支持，正常着色） |
| 逻辑字面量 / 词运算符 | `真 假 空` / `与 或 非` |
| 内建函数 | `打印 文本 整数 小数 长度 范围 类型 总和 最大 最小 绝对值` |
| 原生函数 | `引脚写 引脚读 引脚翻转 串口写 等待毫秒 ADC初始化 ADC读 定时器初始化 定时器计数 定时器延时` |
| 数字 | 整数 `4095`、小数 `4095.0`；`1e3` 这类指数写法标红（对应 E102） |
| 文本 | `"…"`、`'…'`、`“…”`、`‘…’`，转义 `\n \t \\ \" \'` |
| 注释 | `# 到行尾` |
| 原生模块导入 | `导入 引脚` 中的 `导入` 与模块名分别着色 |
| 未支持的关键字 | `继承 最终 用 超` 标红（语言卡里明确不支持） |

### 2.2 编译诊断

打开、输入或保存 `.jsh` 时，扩展把缓冲区同步给 `micc lsp`；服务器在内存里编译并把首条错误推回问题面板，提示文字带错误码（如 `E102：不支持指数形式的数字字面量（如 1e3）`）。

- 输入时也会刷新（防抖 700 ms），可用设置 `li.diagnosticsOnType` 关闭
- 未保存的缓冲区直接按当前文本编译，不写临时文件、不落进仓库
- 编译通过后诊断立即清除
- 找不到 `micc` 时只在文件首行给一条黄色提示，不弹窗、不阻塞编辑

诊断依赖 `micc` 已经构建好：

```powershell
powershell -ExecutionPolicy Bypass -File tools\build.ps1 -SkipTests
```

或用设置 `li.miccPath` 指向任意位置的 `micc.exe`。

### 2.3 跳转到定义

在 `.jsh` 里对标识符按 `F12` 或 `Ctrl+点击`：

| 光标位置 | 行为 |
|---|---|
| 本文件的 `令` / `函数` / `类` / `方法` / `字段` | 跳到定义行（服务器解析当前缓冲区） |
| `接收者.名字`，且 `接收者` 是包名 | 跳到依赖包入口（服务器用 `pack_resolve` 解析 `砾包.toml`） |
| 裸包名（`导入 工具` 中的 `工具`） | 跳到该包入口第 1 行 |
| `导入 引脚` 中的原生模块 | 跳到语言卡里该模块的声明行 |
| 内建函数（如 `打印`）或不存在的名字 | 不跳转，保持原样 |

- 跨文件/跨包与 `micc pack` 使用同一套 `砾包.toml` 解析
- 未保存的缓冲区优先；依赖包的定义从磁盘读取
- 找不到 `micc` 时静默不跳转，不影响编辑

### 2.4 运行与调试

| 操作 | 实际调用 |
|---|---|
| `F5` / 「砾：运行当前文件」 | 无断点：`micc <当前文件> -o <临时.jmb>` → `jmrun <临时.jmb>`；有断点：启动 DAP 会话，由 `micc dap` 拉 `jmrun --dbg --事件流 --break ... <临时.jmb>` |
| `F9` / 「砾：行断点开/关」 | 在当前行切换断点；**每个文档可设多个（合计 ≤8）**，整行淡红底 + 左侧红线 |
| `Shift+F9` / 「砾：设置/清除行断点条件」 | 给当前行设条件（`名字 比较符 字面量`，如 `k == 3`）；留空 = 转为普通断点。输入框只做形状检查，名字与类型由 `jmrun` 判定 |
| 「砾：调试任务过滤（`--task`）」 | 设置/清除绿色任务号（0–3，留空 = 任意任务）；下次 `F5` 生效，需要至少一个断点 |
| `F10` / 「调试下一行」 | 调试会话里发 DAP `next`（行级单步） |
| `Ctrl+F10` / 「调试步过」 | 发 DAP `stepOut`（步过，不进入被调函数） |
| `F5`（调试会话中） | 发 DAP `continue`（继续到下一个断点） |
| `Shift+F5` / 「停止调试」 | 停止当前 DAP 调试会话 |

- 运行前自动保存当前文件；`micc` 失败时直接走编译诊断，不会调 `jmrun`
- 输出流式进「输出」面板的 **砾** 频道；运行期错误同时进**问题**面板
- 有断点时进入标准 DAP 调试会话：扩展启动 `micc dap`，适配器再 spawn `jmrun --dbg --事件流`。
  VS Code 的调试工具栏、变量面板（当前帧局部变量）与调用栈面板都可用；暂停位置由 `stopped`
  事件自动定位，不再弹自定义动作框
- 断点/条件/任务过滤仍由扩展维护：`F9`/`Shift+F9` 改完后，下一次 `F5` 随 launch 配置传给适配器；
  条件拼成 `if 名字 比较符 字面量`，任务过滤拼成 `--task N`，求值仍在 `jmrun`
- 条件断点在整行装饰的悬停提示里显示 `if …`；条件求值失败由 `jmrun` 打印一次警告并按不成立继续
- 没有调试段（`--strip-debug`、旧文件、损坏段）时，错误只按错误码定位到当前文件首行，不弹错

### 2.5 命令

| 命令面板标题 | 命令 ID | 默认快捷键 | 实际调用 |
|---|---|---|---|
| 砾：构建（micc + jmrun + 回归） | `li.build` | `Ctrl+Shift+B`（仅 `.jsh`） | `tools\build.ps1` |
| 砾：构建固件（STM32） | `li.buildFirmware` | `Ctrl+Alt+B`（仅 `.jsh`） | `tools\build-firmware.ps1 -Example <示例名>` |
| 砾：烧录固件（需确认） | `li.flash` | — | `tools\flash-firmware.ps1 -Apply` |
| 砾：诊断当前文件 | `li.check` | — | `micc <当前文件> -o <临时.jmb>` |
| 砾：运行当前文件 | `li.run` | `F5`（仅 `.jsh`） | 无断点 `micc` → `jmrun`；有断点启动 `micc dap` 会话 |
| 砾：行断点开/关（多断点） | `li.toggleBreakpoint` | `F9`（仅 `.jsh`） | 编辑器内状态，启动调试时随 launch 配置下发 |
| 砾：设置/清除行断点条件 | `li.setBreakpointCondition` | `Shift+F9`（仅 `.jsh`） | 随 launch 配置下发条件 |
| 砾：调试任务过滤（`--task`） | `li.debug.filterTask` | — | 随 launch 配置下发 `task`，下次 F5 生效 |
| 砾：调试下一行 | `li.debug.next` | `F10`（仅 `.jsh`） | DAP `next` |
| 砾：调试步过 | `li.debug.stepOut` | `Ctrl+F10`（仅 `.jsh`） | DAP `stepOut` |
| 砾：调试继续 | `li.debug.continue` | — | DAP `continue` |
| 砾：调试单步指令 | `li.debug.step` | — | DAP `stepIn` |
| 砾：调试断点列表 | `li.debug.breaks` | — | 输出面板列出扩展维护的断点 |
| 砾：停止调试 | `li.debug.stop` | `Shift+F5`（仅 `.jsh`） | 停止 DAP 会话 |
| 砾：重新加载语言卡补全 | `li.reloadLangcard` | — | 重新读取 `spec/langcard.json` |
| 砾：取消当前任务 | `li.cancel` | 点状态栏 | 结束当前 PowerShell 子进程 |

- 输出进「输出」面板的 **砾** 频道，实时流式追加
- 编辑器标题栏有「构建」「烧录」两个按钮（仅 `.jsh`）
- 构建固件时，如果当前文件在 `examples\` 下，自动用它的相对路径作 `-Example`（如 `board\ADC采样`），否则用设置 `li.firmwareExample`（默认 `你好`）
- 烧录必须先确认；不会自动执行
- 同一时刻只允许一个任务，运行中状态栏显示进度，点击即取消

### 2.6 补全（语言卡驱动）

补全由 `micc lsp` 从 `spec/langcard.json` 生成（扩展不再自己读语言卡）：

- 关键字：`keywords` 中 `supported: true` 的条目
- 内建函数：`builtins` 的名字与文档
- 原生模块：`导入 ` 后提示模块名（`引脚` / `ADC` / `定时器` / `队列` / `信号量` / `外部中断` / `任务`）
- 原生函数：只在该文件已 `导入` 对应模块后出现

因为砾的标识符是中文，VS Code 的自动弹出不一定会在中文输入时触发，**手动 `Ctrl+Space` 最稳**。
语言卡改动后执行「砾：重新加载语言卡补全」——它会重启语言服务器，重新读取语言卡。

---

### 2.7 格式化

`Shift+Alt+F`（或右键「格式化文档」）请求 `micc lsp` 的 `textDocument/formatting`，与 CLI `micc --format` 是**同一份 Rust 实现**。规则只有三条：

- 行首缩进按 4 空格归一；块层级沿用源码原有的缩进结构（不猜语义）
- 双目运算符（`+ - * / // % ** == != < > <= >= = += -= *= /= %=`）两侧各留一个空格；一元正负号紧贴值
- 字符串、注释原文和空行个数原样保留；行内注释前的空格也不动

纯函数、可幂等：格式化两次结果不变。`verify.js` 有 6 项测这条（含「仓库里已有的示例格式化后应逐字不变」），
`tools/test-lsp.js` 与 Rust 侧单元测试再各测一遍；两者在 57 个示例上逐字一致。

---

## 3. 设置

| 设置项 | 默认值 | 说明 |
|---|---|---|
| `li.miccPath` | `compiler/target/release/micc.exe` | 相对工作区根目录；找不到时回退 release/debug 默认路径 |
| `li.jmrunPath` | `build/jmrun.exe` | `F5` 使用的 `jmrun`；找不到时回退 `build/jmrun` |
| `li.powershell` | `powershell.exe` | 执行 `tools\*.ps1` 的 PowerShell |
| `li.firmwareExample` | `你好` | `build-firmware.ps1 -Example` 的默认值 |
| `li.diagnosticsOnType` | `true` | 输入时是否刷新诊断 |
| `li.langcardPath` | `spec/langcard.json` | 补全数据源，也是 `导入 模块` 跳转的目标 |

---

## 4. 验证

两套测试都不需要板子，也不需要扩展坞：

```powershell
cd editors\vscode
npm install          # 首次
npm run compile

# 1) 纯逻辑 + 真实 CLI：符号表、包解析、运行输出、断点判定
node test\verify.js

# 2) 语言服务器：stdio JSON-RPC（诊断/补全/定义/格式化/退出）
node ..\..\tools\test-lsp.js

# 3) 调试适配器：stdio DAP（断点/条件/栈/变量/单步/停止）
node ..\..\tools\test-dap.js

# 4) VS Code 扩展宿主：真实命令、跳转、诊断、F5/F9/DAP 单步
powershell -NoProfile -ExecutionPolicy Bypass -File test\run-it.ps1
```

- `tools\test-lsp.js` 覆盖 9 项：`initialize` 能力、坏源码诊断（含错误码）、改好清空、补全含 `令`/`打印`、函数定义跳转、格式化、`--format` 与 LSP 结果一致、`shutdown`、干净退出。
- `tools\test-dap.js` 覆盖 21 项：能力声明、`initialized` 顺序、条件断点命中、栈/变量、`next` 行号前进、一次暂停只发一个 `stopped`、条件不成立不停、`continue` 退出、暂停中断开、断点上限。
- `verify.js` 覆盖 44 项：同文件符号/类/方法、跨包 `工具.加一`、裸包名、不存在符号、原生模块语言卡、E007 定位、无调试段退回、断点命中（第 32 行）与未命中（退出码 2），6 项格式化（缩进/运算符空格/幂等/注释与空行/示例零改写/`??` 与安全访问），以及调试事件流、条件断点（`k == 3` 只停一次 / `k == 99` 不停）、`--task 1` 只停子任务。
- `run-it.ps1` 启动真实 `Code.exe --extensionTestsPath`，覆盖 14 项：扩展激活、命令注册（含条件断点与任务过滤）、`c.加`/`c.值`/`查点` 三处同文件跳转、`打印` 不跳转、跨包跳转、`导入 引脚` 跳语言卡、Shift+Alt+F 格式化提供者（含幂等）、F5 错误进问题面板并定位第 3 行、F9 + F5 断点停第 32 行且会话类型为 `li`、DAP 单步后行号前进、再按 F9 清除。
- 集成测试夹具提交在 `editors\vscode\test\fixtures\`；`run-it.ps1` 每次运行先同步到
  `build\editor-it\`（`build` 被 gitignore，所以不能依赖它已存在）。

---

## 5. 边界

- 扩展不修改 `compiler/`、`runtime/`、`firmware/`、`tools/` 的任何文件，只**调用**现有脚本
- 跳转只覆盖 `令/函数/类/方法/字段/包/原生模块`；不做重命名、引用查找
- 调试由 `micc dap` 翻译标准 DAP：变量面板只列当前帧局部变量，调用栈来自 `bt`；F9 断点由扩展维护，VS Code 原生断点在启动时经 `setBreakpoints` 合并，运行中修改下次会话生效
- 条件只支持 `名字 比较符 字面量`（`== != < <= > >=`；整数 / 文本 / `真` / `假`），不支持任意表达式或函数调用；`--task` 只覆盖绿色任务 0–3
- 诊断是「编译一次、报告首条错误」，与 `micc` 命令行行为一致；LSP 只编译当前文件，不做工作区整体编译
- 不上板、不碰串口；烧录只转发给 `tools\flash-firmware.ps1`
- 扩展自身构建产物（`node_modules/`、`out/`、`dist/`）已在根 `.gitignore` 中排除
