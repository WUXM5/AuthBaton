# AuthBaton

[English](README.md) | 简体中文

macOS 菜单栏应用，集中管理多个 Codex（ChatGPT）、Claude Code、Antigravity 桌面版和 Grok Build CLI 订阅账号：登录、续期、查额度、切换默认账号。你继续使用官方客户端，AuthBaton 只负责账号和凭据。账号快见底时，AuthBaton 可以用掉一次重置，或者把接力棒交给另一个账号，让工作接着进行。

> [!NOTE]
> AuthBaton 开发时叫 AuthManager。App 包的文件名（`AuthManager.app`）、数据目录、源码目录和各集成里的名字还沿用旧名。

> [!IMPORTANT]
> 这是非官方项目，与 OpenAI、Anthropic 没有关系。它依赖官方客户端的本地存储格式和未公开接口，官方更新后可能失效。是否符合各服务的使用条款，请你自行确认。

## 功能

- **账号**：在隔离目录登录新账号、纳管当前已登录的账号、导入现有 Codex `auth.json`；把任一账号切换为官方默认登录。
- **认证维护**：本地检查、联网认证检查、按账号自动续期。Claude 当前账号按官方锁协议与 CLI 协同续期；续期回应丢失时自动对账，不重发旧凭据。
- **额度**：每 5 分钟只读查询套餐和模型额度、重置卡和到期时间，快见底时加快查询。Codex 账号另显示可用积分。
- **菜单栏**：默认显示主窗口最后打开的那个工具还剩多少额度，也可以在「设置」里选一两个工具固定显示，左右顺序自己定。鼠标移上去展开面板，点图标让它留着，右键打开菜单。「设置」里还能关掉百分号和悬停展开、让 AuthBaton 登录 Mac 时启动、改重置卡到期前几天提醒。
- **Codex 积分**：在「自动接力队列」点账号的见底规则，打开「换号前优先使用积分」（逐账号设置，默认关）。有可用积分时，当前账号到了见底线也不会自动换走。选「只换号」时，重置卡快到期才会用。套餐用完后，继续使用可能由 Codex 自动扣积分。这个开关只管换号，不能禁止扣费，也不会修改自动充值设置。
- **自动接力** 在 Codex 和 Claude 页分别开启，默认关闭。参与的账号各有一条见底线和一种处理顺序（先重置、先换号、只重置、只换号）。到见底线时自动处理，结果记入执行记录。也可以提前换号。Claude Code 正在用 Fable 时，账号的 Fable 周额度也按这条见底线算，不会换到 Fable 额度已见底的账号。正在用哪个模型从 Claude Code 的会话记录里看，不装 Claude Code 插件也有效。
- **移出自动接力** 只改变参与状态，保留账号、登录记录和规则。自动接力开启时，移出在用账号会先尝试切换到队内可接手的账号。没有可用账号且当前空闲时保留登录。有对话正在运行时，Codex 桌面会先请求确认，只停止已确认的回合并保留记录。Claude Code 和 Antigravity 需要先在客户端停止。状态未确认时账号仍在队列里。仅移出后保留登录的账号不会自动换回。
- **手动换到 Claude Code** 开着自动接力时，从「不参与自动接力」手动换上的账号可用到额度耗尽。5 小时、7 天主额度或正在使用的 Fable 额度用完后，自动换回队内可用账号。队内暂时没有可用账号就保留当前登录，等有账号恢复时再检查。手动换上的账号仍在队外，不执行原有见底线和重置卡规则，也不会被自动选作备用。
- **按周额度富余时间自动排序** Claude 默认开启，Codex 可手动开启。用距离周额度重置的时间减去预计用到见底线所需的时间，就是富余时间，最少为零。富余时间越少，越优先使用。开启自动接力和自动排序后，Claude Code 未见底也可能提前换号，Codex 只在没有任务运行时提前换号。拖动队列或手动换号后，自动排序暂停 10 小时，见底时仍按规则接力。按提示提前换回不暂停排序。
- **Codex 桌面（实验）** 使用当前版 ChatGPT 桌面和随附的 Codex app-server，不需要调试端口。开启热切换后，如果已有窗口尚未连接专用服务，等任务结束后点一次「重新打开桌面」。当桌面与本机默认登录的用户和工作区一致，且该账号已添加到 AuthBaton 时，AuthBaton 会在桌面空闲后自动接管当前登录。上次选择的账号不会覆盖当前登录。手动换号要求桌面空闲。自动接力可暂停当前轮次，换号后在原会话中开始新一轮。桌面可能会重建窗口。
- **Claude**：不退出客户端换号（运行中的会话约 30 秒内生效）；5 小时窗口预热：用官方 CLI 发一条 Haiku 消息，让账号的 5 小时窗口在你开工前就开始计时。每个 Claude 账号默认打开：AuthBaton 按这台 Mac 上平时几点开始用来定时间，按接力顺序错开各个号；每个账号都可以改成固定整点或关掉。
- **Claude 桌面**：Claude 桌面版每个账号、每个组织的本地 Code 会话列表保持一致，换号后侧栏不再是空的（对话原文本来就在 `~/.claude/projects` 共用）。不退出登录切换桌面账号（macOS）：Claude 退出，现在的登录原样存好、换上另一个，再打开 Claude。快照和留 30 天的回收站让每次改动都能撤回。移植自 [cc-same](https://github.com/songkeys/cc-same)（MIT）。后台同步默认关闭。Claude 页分别显示 Claude Code 的登录期限和桌面版启动 Code 会话的状态。桌面已有授权仍能使用时，可以继续工作，稍后再更新桌面登录。Claude Code 和桌面版共用一个「Claude」页：额度和重置卡跟着账号走（经它在 AuthBaton 里的登录查），换号可以只换 Claude Code、只换桌面或一起换；只用一边时页面只放那一边。
- **Claude 桌面 Code 无感换号（macOS，可选）**：面向同一 Team 组织里的账号。在 AuthBaton 切 Claude Code 账号后，Claude 桌面版 Code 标签在对话中途立即跟着切换，无需重启桌面。配套的系统插件仅通过本机 `0600` Unix socket 向 AuthBaton 借用当前同 Team 账号的短期 access token（不触碰 refresh token，不写盘，不改环境变量），在内存中就地替换请求头与 `metadata.user_id`，仍由 Claude 桌面内置引擎原生直连 Anthropic。开启自动接力后，队内账号遇到限流（429）时，会依次尝试同 Team 的队内可用账号。插件 2.0.6 配合新版服务，并发请求会共享已被限额的账号信息，先让少量请求试用下一个账号，再恢复并发。手动换上的队外账号遇到明确的额度拒绝时也能这样换回。普通限流先复查额度。无可用账号时保留原登录。登录被拒（401）、暂时读不到或已到期时，先等待新登录：队列里有可接手的账号时最多 4 秒，没有时最多 15 秒。等不到就交给队内可用账号，需要重新登录的账号不用等。手动换上的队外账号只重试原登录。插件 2.0.5 起，如果续期和接力都不成功，会提示手动处理，不再用桌面自己的登录重发，除非桌面登录的就是这个账号。插件 2.0.7 起，提示会写明是哪个账号、什么原因、该怎么办。额度用完后 Anthropic 会再给一小段余量，Claude Code 这时会让模型尽快收尾。插件 2.0.9 起，有账号可以接手时不再出现这个提示，对话接着用下一个账号；没有时照常提示。终端里的 Claude Code 也一样。首次开启需输入一次管理员密码安装插件；Claude 首次引导里默认勾上，但你继续之前不会安装。装着的插件比 App 带的旧时，Claude 页、侧栏和菜单栏会提醒你更新（再输一次密码）。随时可在 Claude 页一键关闭或完整卸载。
- **Antigravity 桌面版（macOS）**：保存桌面现在登录的账号，或在浏览器里登录新账号。换号几秒内生效，不用重启桌面。额度按模型组（Gemini；Claude 与 GPT）显示 5 小时和每周窗口，还有存着的重置卡。Antigravity 有自己的自动接力队列，只看 Gemini 额度（Gemini 到见底线时换号或用重置卡；Claude 与 GPT 的额度只显示，用完也不换号），还有 Gemini 5 小时窗口的预热，都默认关闭。移除桌面正在用的账号，桌面会退出登录。不支持 agy CLI；agy 在运行时 AuthBaton 不换号、也不让桌面退出登录，因为它会把旧登录写回去。
- **用量**：「用量」页按天、账号和模型显示 Claude Code、Codex、Antigravity 用了多少，以及折成 API 价是多少钱，数据来自本机的会话记录（`~/.claude/projects`、`~/.codex/sessions`、`~/.gemini/antigravity*/brain`）。Claude Code 和 Antigravity 的记录不写是哪个账号，AuthBaton 按自己换号的时间分；0.45.0 之前的用量记成「未知账号」。价格和 cc-switch 一样：内置一份、可以手改，常用模型每 6 小时从 models.dev 更新。
- **安全切换网络（macOS）**：切 Wi-Fi 会切断所有正在传输的模型回复，而 Claude Code 不会续写已经开始输出的回复。选好下一个网络（Wi-Fi 或你的 iPhone 热点），AuthBaton 只在 AI 客户端都没有回复在进行时才切：期间 Claude Code 插件暂停发新请求；Codex（CLI 和桌面）看会话记录里有没有开始了还没结束的一轮；Claude 桌面版和没装插件的 Claude Code 经 mihomo 控制接口或 `nettop` 观察。浏览器和其他程序不等。5 分钟等不到就放弃，网络不动。iPhone 热点经接力远程打开，不用碰手机。Wi-Fi 密码第一次切换时输入，连上后记住，直到它不能用为止。
- **集成**：pi 扩展按账号取用 access token，并给 Codex 模型提供 Codex 自己的联网搜索（`web_run`）和出图（`image_gen`）；Claude Code 配套插件上报额度，被额度打断的一轮在换号后自动续跑，切网期间新的模型请求会等新网络连上再发。
- **个人云端（可选）**：部署到你自己 Cloudflare 账户的 Worker 集中续期，多台设备共用同一批账号。同步上去的 Antigravity 账号只保存：每台 Mac 拿到整份登录，由它自己的 Antigravity 续期。见 [`cloud/`](cloud/README.zh-CN.md)。
- **外部账号来源（可选）**：用外部凭据中心网页上给的配对串，把 AuthBaton 连到一个集中保存一批账号登录的凭据中心。它的 Codex 和 Claude 账号会连同额度和重置卡显示出来；每个账号可以选这台 Mac 只看、可以用重置卡，或者还能换上并加入自动接力。可以换上并且加入了自动接力的外部账号，之后和本机账号一样用：预热、Code 无感换号、pi 都算它，登录和续期仍在来源。本机也登录了的同一个账号只显示本机那份。它的 Antigravity 账号显示在 Antigravity 页：只看的号显示中心读到的额度；设成可以用重置卡或可以换上的号，中心把整份登录交给这台 Mac，和本机账号一样存着（各自续期）。改回只看、中心删号或停用、中心吊销这台 Mac、或者断开来源时，本机这份就删掉；桌面正用着它的话，先换到下一个能用的号，没有就退出登录。

> [!TIP]
> 同一 Team 组织的 Claude 账号共享 prompt cache：换号后，下一个请求仍能读到这段对话的缓存，新账号不用把整段上下文重新写进缓存。实测（Claude Code 2.1.303，Haiku 5.5 和 Opus 5.5，同一会话来回切换 5 次），每次换号后的第一个请求都从缓存读到了之前的整个前缀（99.9%）。不同组织的账号之间没有测试。

## Grok Build CLI

打开「Grok」页会检查本机登录，核对后点「加入」；也可以点「添加账号」，由官方 CLI 在临时目录里登录。登录保存在本机钥匙串，由官方 CLI 续期。查备用账号的额度不会动当前登录。

- **换号**由你手动确认，没有自动接力。打开着的 Grok 窗口共用登录时会一起换过去，换之前先确认里面没有正在进行的任务。两个账号不在同一个团队时，要先关掉窗口。
- **启动方式**：在「设置 → 终端启动方式」里打开「窗口共用登录」，以后直接运行 `grok` 就会生效；单次跳过用 `grok --no-leader`。「恢复原设置」只撤销 AuthBaton 写过且没再改动的那一项。
- **云端续期**：转到[个人云端](cloud/README.zh-CN.md)后，配对的每台 Mac 都能使用。这类账号在独立目录 `~/.grok-authbaton` 里运行，启动命令在页面上；Pi 也能直接使用。
- **用量**：「用量 → Grok」按本机 `usage.json` 统计模型调用次数、轮次结束时间和 CLI 报告的费用。缓存不重复计入输入，没有可靠身份的记录显示为「未归属」。这部分费用和等价 API 估算分开，不代表账单。

## 安全边界

- 凭据只出现在 AuthBaton 的 Keychain Vault、官方客户端需要的存储位置和进程间私有管道里，不写入 SQLite、界面 IPC 或日志。
- 命令行参数只有一个例外：写入 Claude 或 Codex 官方 Keychain 条目时，如果内容超出 `security -i` 的 4096 字节单行上限，会改作 `/usr/bin/security` 的命令行参数传入。写入的那一刻，同一 macOS 用户下的进程能在进程列表里看到它。
- 官方桌面和 AuthBaton 通过私有 Unix 套接字直接连接同一个 app-server。AuthBaton 核对桌面与后端进程、套接字归属及权限，并通过系统确认桌面子进程与该服务直接相连。外部登录请求续期时，只提供本次授权账号的访问凭据。重启 AuthBaton 可以接回原服务，退出桌面后服务随之结束。
- AuthBaton 通过当前用户的 `launchd` 临时启动桌面自带的 Codex 服务。服务随桌面退出，不会给 Dock 增加 CodexCLI 图标，也不会添加登录项。Codex 任务通过 Apple 事件控制其他应用时，系统弹窗中显示的申请方可能是 **ChatGPT**。内置 CLI 有独立的应用身份，即使桌面主程序已有权限，系统也可能再次询问。AuthBaton 不会更改已有授权。升级时如果旧版服务还在运行，等任务结束后点一次「重新打开桌面」即可启用新的启动方式。
- 开启 Codex 桌面热切换后，AuthBaton 运行期间会在登录会话环境里设置 `CODEX_ELECTRON_DISABLE_QUIT_CONFIRMATION=1`（`launchctl setenv`），关闭热切换或退出 AuthBaton 时清除。这样从 Dock 打开或更新后重启的桌面为连接专用服务自动重启时，不会停在退出确认上；AuthBaton 自己打开的桌面传入 `=0`，退出时照常确认。重启前会在 Codex 桌面自己的日志（`~/Library/Logs/com.openai.codex/`）里查找该进程「启动完成」的那一行，启动完成前不会让它退出；只读这一行，不保存日志内容。
- Claude Code 可能在会话的登录换到另一个账号后停下这个会话，问「This session belongs to another account」（2.1.333 起，由 Anthropic 决定开不开），正在跑的那一轮就此中止。换号正是这种情况，所以 AuthBaton 在把 Claude Code 的默认登录换到另一个账号之前，以及启动时有两个及以上 Claude 账号时，会在 Claude Code 的用户设置（`~/.claude/settings.json`，设了 `CLAUDE_CONFIG_DIR` 时是那里的 `settings.json`）的 `env` 里加上 `"CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1"`。只写这一个键，只在文件里还没有这个键时写（已有的值不管是什么都保留），文件其余字节原样不动；文件读不成 JSON 时什么都不写，换号照常进行。
- Claude 桌面：换号时把桌面版整套登录（`Cookies`、`Local Storage`、`Session Storage`、`IndexedDB`、`WebStorage` 和 `config.json` 里的三个键）在 Claude 退出后移进 `~/Library/Application Support/AuthManager/claude-desktop/logins/<账号>`，再把另一个移回来，同一块盘上改名完成。这些文件由 Claude 用它自己的 Keychain 密钥加密，AuthBaton 不解密、不读、不续期、不外传，只有一个由你自己打开的例外：对只在桌面登录过、没有 AuthBaton 登录的账号，可以让 AuthBaton 经桌面的登录查额度。这时 macOS 会在 AuthBaton 每次启动后问一次能否使用「Claude Safe Storage」密钥，密钥只放在内存里；AuthBaton 只解密 Claude `config.json` 里的 OAuth 令牌缓存（不解密 Cookies），只用未过期的 access 发额度请求（`GET /api/oauth/usage`），不续期、不用它领重置卡、不发模型请求、不写 Claude 的文件。默认关闭，可以在 Claude 页底部关掉。会话列表只复制、不做链接（Claude 遇到软链文件夹会存不住会话）。Claude 桌面版按账号记着能不能用 Bypass 权限模式（`claude_desktop_config.json` 的 `preferences.bypassPermissionsGateByAccount`）。从开着它的账号换到没开的账号时，AuthBaton 会替换上的账号打开，并在确认框和结果里写明；只开不关，这个文件里别的内容不动。不这样做的话，在新账号下启动的会话会退出 Bypass 模式，收不到子会话发来的消息。AuthBaton 用空环境启动 Claude。为了知道 Code 标签要不要重新登录，Claude 开着时 AuthBaton 会读 Claude 自己的 `main*.log`（`~/Library/Logs/Claude/`），检查登录过旧、使用已有授权、会话启动结果与登录重置的记录。状态保留在内存中，日志原文不另行落盘。
- Claude 桌面 Code 无感换号（macOS，可选）：开启时请求一次管理员密码，把受管插件装进 `/Library/Application Support/ClaudeCode/plugins/authbaton-relay/` 并在 `/Library/Application Support/ClaudeCode/managed-settings.json` 登记（保留已有设置；卸载时还原或删除该文件）。仅在 Claude 桌面 Code 标签（`CLAUDE_CODE_ENTRYPOINT=claude-desktop`）中，插件向 `~/Library/Application Support/AuthManager/claude-desktop-relay.sock`（0600，只接受同一 macOS 用户）获取当前同 Team 账号的短期 access token 与 `account_uuid`，在内存中就地替换 `Authorization` 与 `metadata.user_id`，仍由 Claude 桌面内置引擎原生直连 `api.anthropic.com` 发送 `POST /v1/messages` 及其下的模型请求（不碰 `count_tokens` 和 `batches`）。在终端的 Claude Code 会话（`cli`、`sdk-cli`）里，同一个插件不改请求：`POST /v1/messages` 或其下的模型请求收到 401 时，它经同一个 socket 告诉 AuthBaton（`POST /v1/refused`，只带会话类型），最多等 15 秒让 AuthBaton 把默认登录同步到最新，再把这个 401 原样交还 Claude Code，由它自己重读登录并重发；这条路由不传凭据和账号标识。插件 2.0.9 起，额度用完后仍被放行的响应（带 `anthropic-ratelimit-unified-grace-*` 响应头）也会告诉 AuthBaton：桌面 Code 标签随请求结果一起报；终端走 `POST /v1/grace`，同样只带会话类型，最多等 15 秒让 AuthBaton 查一次额度并按规则换号。只有确实有账号接手时，插件才去掉这几个响应头，响应的其他内容不变。refresh token 绝不离开 AuthBaton，令牌不写盘也不进环境变量。初次请求时如果 AuthBaton 没在运行、无感换号关着或组织不一致，仍使用桌面默认登录。已经通过插件发出的请求被限流或拒绝后，只能用原账号续期后的登录或队内同 Team 的可用账号重试。插件 2.0.6 为一次 429 换号保留最多 10 秒来发起重试，包含等待其他请求的时间。每个账号在这次换号中最多尝试一次，不额外发送模型请求来探测额度，也不会因超时打断已经发出的请求。请求没能发出时，插件从 AuthBaton 拿到一句说明显示在对话里，其中有账号名称。`claude-desktop/relay.log`（0600，满 256 KB 轮换）会记下请求类别、这次的原因类别、模型和等待时长，不含凭据、账号名称、账号 ID 或组织 ID。
- 切换网络：在切换框里输入的 Wi-Fi 密码从界面单向传给服务一次（不会再回到界面），加入成功前只在内存里，成功后存进 Vault，加入被拒就丢掉。加入用 `/usr/sbin/networksetup -setairportnetwork`，它只接受命令行参数形式的密码：它运行的几秒内，同一 macOS 用户下的进程能在进程列表里看到。iPhone 热点的密码由手机经 Sharing.framework 的私有接口 `SFRemoteHotspotSession`（热点组件）给出，不保存。只有你发起后才会改 Mac 的 Wi-Fi。切完的核对是一个不带认证的 `api.anthropic.com` 请求，不是模型请求。`network-log.jsonl`（0600）只记时间、网络名和结果。
- 外部账号来源：配对串里的设备密钥和入口令牌存在 Vault 里，不进配置文件、数据库、IPC 和日志。查额度和换号用的是向中心领的短期 access token（从不领 refresh token），只放在服务内存里；允许这台 Mac 用的 Antigravity 账号例外：中心交来整份登录，AuthBaton 存在 Vault 里；换上外部账号时写入的是只有 access 的登录，和个人云端一样。加入自动接力的外部账号，预热、Code 无感换号和 pi 用的也是这份领来的 access token，和本机账号一样。中心续期后，之前领到的 access token 可能立刻失效（Claude 实测如此），所以 AuthBaton 看到中心列表里的版本变新，一分钟内就重领；收到 401 时请中心续期，每个账号每分钟最多一次。每次读到额度后，把读到的额度窗口和重置卡回报给中心。断开时删掉外部账号和密钥，设备由中心在它自己的网页上吊销。
- Antigravity 桌面版：桌面版和 agy CLI 共用登录钥匙串里当前的那条登录（服务 `gemini`，账户 `antigravity`；新版桌面上登录的存在 `antigravity-unified`）。标志文件 `~/.gemini/antigravity-unified-session` 决定当前用哪条，AuthBaton 换号时一并维护它。AuthBaton 用 `/usr/bin/security` 读写它，每个账号的那份存在 Vault 里；换号后只请桌面自己的语言服务接上新登录（`HasAuthToken`）。AuthBaton 从不自己拿 Antigravity 登录给 Google 发请求：查额度、重置卡、登录和预热都经桌面的语言服务，或者经同一个程序的私有副本（登录成某一个账号）发出。私有副本跑在沙箱里，不能运行 `/usr/bin/security`、`/usr/bin/open`，也不能写真实的 Antigravity 目录；它的目录在 `~/Library/Application Support/AuthManager/antigravity/runs/` 下，停下就删。开启个人云端后，你同步的 Antigravity 账号会整份存在你自己的 Worker 里，交给你配对的其他 Mac（`lease` 角色的设备拿不到）；Worker 从不把它发往别处。从云端移除后，你配对的其他 Mac 读到列表里没有它，也会删掉自己的那份（正用着它的桌面会退出登录）；别处已经拿到的那份，要在 Google 账号里撤销 Antigravity 的授权才收得回。Antigravity 的条款不允许借其他软件使用它的登录。AuthBaton 只在钥匙串和 Vault 之间搬登录、让官方程序去用，但 Google 仍可能限制账号，AuthBaton 不能保证不会。
- 界面进程拿不到凭据（你输入的 Wi-Fi 密码除外）；Rust 服务是账号状态的唯一来源，IPC 响应使用字段白名单。
- 除预热外，AuthBaton 不发起模型请求，也不用模型请求冒充认证检查。预热有两种：Claude 预热（默认打开，每个账号都可以关掉），以及 Antigravity 预热（默认关闭，在官方语言服务里发起一段很短的对话）。为了给预热定时间，服务在数据库里记着这台 Mac 上什么时候在用 Claude（10 分钟一格，最近 56 天），从额度变化和插件上报的轮次推算；这份记录不离开本机。
- 开启 Claude 自动接力后，AuthBaton 每 15 秒读一次 Claude Code 近期会话记录的末尾（`~/.claude/projects`，设了 `CLAUDE_CONFIG_DIR` 时是那里的 `projects`），看最近一次 Fable 回复和最近一次用量限额是什么时候。只保存最近用过 Fable 的时间，不保存对话内容，也不离开本机。
- 用量统计：App 自带的 `usage-service` 每 10 分钟把会话记录里的 token 数导入 AuthBaton 数据目录下的 `usage.sqlite3`；服务另记 `usage-timeline.jsonl`（换号的时间和账号 ID）。两者都不含凭据和对话内容，也不离开本机。AuthBaton 每 6 小时下载一次 models.dev 公开的价格表，这个请求不带凭据，也不发送任何账号或用量信息。
- 更新：AuthBaton 每小时从本仓库最新的 GitHub Release 下载一次 `appcast.xml`，有新版本时再下载更新包；不发送账号数据或系统信息。只有 EdDSA 签名和 App 内置公钥对得上的更新才会安装。
- 运行目录 `~/Library/Application Support/AuthManager/` 权限 0700，socket 和数据库 0600。桌面操作记录 `desktop-log.jsonl`（0600，超过 512 KB 轮换一次）只记时间、对 Codex 桌面做的操作、账号 ID 和固定原因，不含凭据。保护对象是误操作和凭据外泄，不能防御同一 macOS 用户下的恶意程序。

## 对照 Anthropic 条款

Claude Code 的[法律与合规页](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use)对用 Claude 订阅登录定了几条规矩。下表逐条写出 AuthBaton 的做法（按 2026-11-02 的页面核对），不符合的地方照实标出。

| Anthropic 的规定 | AuthBaton 的做法 |
|---|---|
| 登录 Claude 账号必须走 Anthropic 自己的流程；第三方不能在自己的应用里提供 Claude.ai 登录。 | 符合。添加账号、重新登录都是在隔离目录里运行官方的 `claude auth login --claudeai`，在 Anthropic 的页面上登录。AuthBaton 只把登录链接交给你，你可以直接打开，也可以复制到想用的浏览器里；它没有自己的登录。 |
| 开发者不能收集、存储或中转 Claude.ai 凭据或会话令牌。 | **不符合。** 当前账号以外的账号，令牌存在 AuthBaton 的 Keychain Vault 里，由 AuthBaton 用 Claude Code 的 OAuth 客户端自己续期；开启个人云端后，由你自己 Cloudflare 账户里的 Worker 保存和续期。Claude 桌面版为换号存起来的登录，是 Claude 自己写的加密文件，原样放在本机；只有你打开「经桌面的登录查额度」时，AuthBaton 才会打开它们，而且只用来发上面说的只读额度请求。令牌只在你的 Mac 和你自己的 Cloudflare 账户里；你配对的外部来源里的账号由那个来源保存和续期，AuthBaton 只领短期 access token。 |
| 不能用订阅凭据替用户转发请求。 | 符合。AuthBaton 没有服务器，不替任何人发模型请求，也不共享账号；对话由未经修改的 Claude Code 直接发给 Anthropic。AuthBaton 唯一发起的模型请求是预热（默认打开，每个账号都可以关掉），也经官方 CLI 发出。pi 扩展只拿 Codex 的令牌，拿不到 Claude 的。 |
| OAuth 用于订阅用户正常使用 Claude Code 和 Anthropic 自己的应用；用自己的订阅登录未经修改的 Claude Code 不受限制。 | **部分符合。** Claude Code 没有被修改。但 AuthBaton 自己也会拿令牌调用 Anthropic 的账号接口：续期、查额度和账号资料、使用你选定的重置卡。这些都不是模型请求。 |
| Pro、Max、Ultra 套餐公布的用量上限以个人正常使用为前提。 | **由你决定。** 所有账号都应当是你自己的；外部来源的账号应当是你有权使用的。见底自动换号默认关闭；开启后，工作会换到你的另一个订阅上继续。 |

换号是在持有 Claude Code 自己的锁时，把选中的账号写进 Claude Code 自己的存储。Anthropic 的文档写了「每个账号一个 `CLAUDE_CONFIG_DIR`」的多账号用法，没有写切换默认登录这种做法。Anthropic 可以不经通知执行这些规定，AuthBaton 不能保证账号不受限制。

## 架构

```mermaid
flowchart TD
    UI[SwiftUI 窗口与菜单栏] -->|Unix socket JSON| S[Rust 账号服务]
    S -->|私有管道| H[credential-store：Vault / SQLite]
    S -->|私有管道| K["/usr/bin/security：官方 Keychain 项"]
    S --> L[官方 Codex / Claude CLI 登录]
    S -->|curl| API[官方续期与额度接口]
    D[Codex 桌面] <-->|私有 Unix 套接字| AS[桌面自带的 Codex app-server]
    S <-->|登录、续期和任务控制| AS
    P[pi 扩展] -->|pi.sock| S
    M[Claude Code 插件] -->|claude-mod.sock| S
    CR[Claude 桌面 Code 插件] -->|claude-desktop-relay.sock| S
    S -->|"私有管道：热点密码"| HS[hotspot-helper]
    HS -->|接力| PH[iPhone 热点]
    S -->|networksetup| WIFI[Wi-Fi]
    S -.->|可选| W[个人云端 Worker]
```

| 路径 | 内容 |
|---|---|
| `services/auth-service/` | Rust 账号服务：账号目录、续期、额度、切换、自动策略、IPC |
| `macos/Sources/AuthManager/` | SwiftUI 界面与菜单栏 |
| `macos/Sources/CredentialStore/` | 固定版本的 Keychain Vault / SQLite 组件 |
| `macos/Sources/HotspotHelper/` | 发现附近的 iPhone，经接力打开热点 |
| `integrations/pi/` | pi 扩展与安装脚本 |
| `integrations/claude-code/` | Claude Code 配套插件 |
| `integrations/claude-desktop-relay/` | Claude 桌面 Code 无感换号受管插件 |
| `cloud/` | 个人云端 Worker |
| `scripts/` | 构建脚本、界面预览与交互检查、各类合成测试 |

## 安装

从 [Releases](https://github.com/WUXM5/AuthBaton/releases/latest) 下载 DMG，把 `AuthManager.app` 拖进「应用程序」。需要 Apple 芯片的 Mac，macOS 14 或更高。

App 只有 ad-hoc 签名，没有经过 Apple 公证，从网上下载后 macOS 会拦下它。第一次打开前，先去掉下载隔离标记：

```bash
xattr -dr com.apple.quarantine /Applications/AuthManager.app
```

从 0.31.0 起，AuthBaton 会自己更新（0.30 及更早的版本要手动换一次）：每小时查一次 GitHub，在后台下载新版本。下载好后弹一个窗口，写着这一版改了什么，问你要不要现在安装。它只在不打扰你的时候出来：AuthBaton 刚打开时、你把 AuthBaton 切到前面或点它的菜单栏图标时、离开电脑 5 分钟后。点「安装并重启应用」，几秒内装好并重新打开；点「退出应用时安装」，第二天再问，期间退出 AuthBaton 就会装上。0.37.3–0.40.1 每天查一次，下载好后等 AuthBaton 空闲时不问就装；更早的版本退出时安装。菜单「AuthBaton → 检查更新…」马上检查。不想让它自动检查，在「设置」里关掉「自动检查更新」。更新后主窗口会弹一次这一版改了什么，菜单「AuthBaton → 更新记录…」可以再看。更新经 [Sparkle](https://sparkle-project.org) 下发，解压前先核对 EdDSA 签名；装上的新版本没有下载隔离标记，所以 `xattr` 只需要第一次跑。

## 构建

需要：

- 运行：macOS 14 或更高。
- 构建：Rust 1.89+；Xcode 命令行工具里的 **macOS 26.5 SDK**（`scripts/build.sh` 固定使用它，因为 27.0 SDK 声明了 SwiftUI 宏却没带宏插件）。
- 测试：Node 22.6+。

```bash
cargo fetch --locked          # 构建脚本离线构建，先拉取依赖
bash scripts/build.sh         # 输出 dist/AuthManager.app（本地 ad-hoc 签名）
open dist/AuthManager.app
```

设置 `AUTHMANAGER_BUILD_APP=<路径>.app` 可以输出到别处，避免覆盖正在运行的 App。

> [!WARNING]
> 首次启动会把内附的 `credential-store` 复制成 `~/Library/Application Support/AuthManager/credential-store-v1`，Vault 里的 Keychain 项只认这份文件的代码签名。不要删除或替换它，否则已保存的凭据将无法读取。

## 测试

```bash
cargo test --locked --offline -- --test-threads=1      # 必须串行：部分测试共用全局场景
cargo clippy --locked --offline --all-targets -- -D warnings
node --test cloud/test/*.test.ts
(cd integrations/pi && node --experimental-strip-types --test test-*.ts)   # 需要全局安装 pi
bash scripts/accounts-preview/render.sh interact        # 编译生产界面接合成服务，用 OCR 驱动交互检查
```

运行 `bash scripts/test-desktop-vm.sh dist/AuthManager.app` 可验证 Codex 桌面热切换。脚本复制一台干净的 Tart 虚拟机，默认镜像为 `ui-base`，也可用第二个参数指定。虚拟机里运行构建包的账号服务和本机安装的 ChatGPT 桌面，使用合成账号、本地模拟接口和模拟续期命令，检查首次自动接管、在桌面另行登录后重连、401 恢复、换号、进程归属和退出。每次启动都检查只有桌面登记为前台应用，退出时检查临时任务已移除。脚本还会在虚拟机里向访达发送 Apple 事件，核对系统日志中的责任进程，不点授权弹窗。测试完成后删除复制机。

需要真实环境的测试默认跳过：`cargo test --locked --offline native_ -- --ignored --test-threads=1` 先要构建好 App，会读写系统 Keychain（只用合成账号）；`scripts/claude-protocol/live-hot-switch.py` 用隔离的 `CLAUDE_CONFIG_DIR` 驱动真实 Claude CLI。

## 集成

- **Pi** 运行 `node integrations/pi/install.ts` 预览，加 `--install` 安装或升级。重开 Pi 后用 `/authbaton` 更新账号，在 `/model` 中选择 `authbaton-codex` 或 `authbaton-grok` 跟随当前账号，也可按账号名固定。旧 Codex 模型名继续兼容。默认升级保留已有账号绑定和 Pi 登录。只有显式添加 `--migrate-legacy-oauth` 才迁移旧版独立 Codex 登录。
- **Claude Code**：`bash integrations/claude-code/install.sh` 会把插件复制到 App 的数据目录并打印该目录；在 `~/.claude/settings.json` 的 `env` 里把 `CLAUDE_CODE_PLUGIN_DIRS` 设为这个目录。
- **个人云端**：见 [`cloud/README.zh-CN.md`](cloud/README.zh-CN.md)。

## 许可

AuthBaton 按 [MIT License](LICENSE.md) 发布。

`services/claude-desktop/` 里的 Claude 桌面会话同步与换号派生自 Songkeys 的 [cc-same](https://github.com/songkeys/cc-same) 0.1.12，按 MIT License 发布，许可声明见 [`services/claude-desktop/LICENSE-cc-same.txt`](services/claude-desktop/LICENSE-cc-same.txt)。

`services/usage/` 里的用量统计（读 Claude Code、Codex、Antigravity 的会话记录、计价和汇总查询）派生自 Jason Young 的 [cc-switch](https://github.com/farion1231/cc-switch) 4.0.50，按 MIT License 发布，许可声明见 [`services/usage/LICENSE-cc-switch.txt`](services/usage/LICENSE-cc-switch.txt)，改了哪些写在 [`services/usage/UPSTREAM.md`](services/usage/UPSTREAM.md)。

`integrations/pi/authbaton/` 里 `web_run`（`web-run.ts`）和 `image_gen`（`image-gen.ts`）两个工具的说明和参数结构改编自 [OpenAI Codex](https://github.com/openai/codex) rust-v0.163.0（Copyright 2025 OpenAI），按 [Apache License 2.0](http://www.apache.org/licenses/LICENSE-2.0) 发布；改了哪些写在各自的文件头。

`macos/Sources/AuthManager/LoopKit.swift` 里的 ChatGPT、Claude、Antigravity 标志取自 [Lobe Icons](https://github.com/lobehub/lobe-icons) 1.107.0，按 MIT License 发布，许可声明见 [`macos/LICENSE-lobe-icons.txt`](macos/LICENSE-lobe-icons.txt)。标志的商标权归各自公司，这里只用来标明账号属于哪个工具。

更新功能用的是 [Sparkle](https://github.com/sparkle-project/Sparkle) 2.10.1，按 MIT License 发布（另含它所带代码的许可），许可声明随 App 放在 `Contents/Resources/LICENSE-Sparkle.txt`。
