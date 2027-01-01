# AuthBaton 个人云端

[English](README.md) | 简体中文

可选组件：部署在你自己 Cloudflare 账户里的 Worker + SQLite Durable Object，集中保存并续期 refresh token，让多台设备共用同一批账号。它不代理模型请求，也不记录请求体或凭据。macOS 客户端在「个人云端」页填写 Worker 地址并配对设备。

账号也能转回某一台设备：`/v1/export.begin` 把完整凭据交给这台设备并停止云端续期，`/v1/export.commit` 随后从 Worker 删除该账号，`/v1/export.abort`（或一小时内没有提交）让它回到云端续期。`/v1/accounts` 列出每个账号最近 30 天用过它的设备，`/v1/leave` 让设备自行断开配对。

Antigravity 账号在这里只保存、不续期。`/v1/sync.put` 按邮箱一账号一份，存下设备上的整份 Antigravity 登录，refresh token 变了才算新版本；`/v1/sync.get` 把它交给你的另一台设备，由那台自己续期（Google 不轮换 refresh token，几份互不影响）。Worker 从不把 Antigravity 登录发往任何地方：它不能领取、检查、转回，也不能打开续期。`/v1/remove` 删掉 Worker 里的那份；你配对的其他 Mac 上的 AuthBaton 读到列表里没有它，也会删掉自己的那份。别处已经拿到这份登录的，要收回只能在 Google 账号里撤销 Antigravity 的授权。

设备配对时可以声明角色 `lease`（`/v1/pair.begin` 带 `"role": "lease"`），管理页在授权前显示这个角色。这样的设备只能列出账号、领取短期 access，不能导入、取回、移除或修改账号，也看不到、拿不到 Antigravity 账号，适合只用你的账号跑任务的机器。`/v1/lease` 可带 `min_validity_s`（最多 3600）：access 撑不到这么久时，在这次回复里续期；把 access 再交给进行中任务的设备，会在旧 access 失效前拿到新的。

## Grok 账号

Grok 账号和 Codex、Claude 用同一套接口：`import`、`lease`、`check`、`export.*`、`remove`。已配对的完整角色设备都能领取，不用逐台批准；`lease` 角色的设备领不到 Grok。

- 转到云端：Worker 先向 xAI 核对用户和团队，再接手续期。原来那台 Mac 上直接运行的 `grok` 会退出登录，改用独立目录启动。
- 续期：到期前自动向 xAI 续期，设备只拿到短期 access。网络失败或 xAI 暂时出错时，账号标为待确认并自动重试；xAI 明确拒绝后才需要重新登录。每次失败的原因和时间记在账号上（`last_failure`）。
- 旧版 Worker 里用 `grok.*` 接口保存的账号，在新版第一次启动时自动转成普通账号，不用重新登录。
- Pi 使用 Grok 账号时，登录里要有 `api:access` 权限。

## Worker 配置

| 名称 | 类型 | 说明 |
|---|---|---|
| `VAULT_KEY` | Secret | 32 字节随机值的 base64，用于加密 Durable Object 里的凭据 |
| `ACCESS_TEAM` | 变量 | Cloudflare Access 团队名（`<team>.cloudflareaccess.com`） |
| `ACCESS_AUD` | 变量 | 保护该 Worker 的 Access 应用 AUD |
| `OWNER_EMAIL` | 变量 | 唯一允许管理的 Access 登录邮箱 |

缺任何一项，Worker 都返回 `deployment_not_configured`。管理页只接受通过 Access 校验的 `OWNER_EMAIL`。

## 命令

均在仓库根目录执行。构建和运行时测试使用你已经装好的工具目录（含 `wrangler`），脚本不会安装依赖，也不读取 Wrangler 的登录状态。

```bash
node --test cloud/test/*.test.ts                      # 合成 core/alarm 回归
node cloud/scripts/build.ts <工具目录>                 # 生成 dist/cloud/worker.js
node cloud/scripts/runtime-test.ts <工具目录>          # Miniflare + 全 mock 上游，验证实际 Worker 与持久重启
CLOUDFLARE_ACCOUNT_ID=<账户 ID> node cloud/scripts/deploy-personal.ts           # 只打印部署计划
CLOUDFLARE_ACCOUNT_ID=<账户 ID> node cloud/scripts/deploy-personal.ts --apply   # 上传 dist/cloud/worker.js
```

`--apply` 从 `dist/cloud-bootstrap/personal-api-token` 读取 API token，文件权限必须是 0600。也可以直接用 `wrangler deploy`（配置见 `wrangler.jsonc`）。
