import AppKit
import SwiftUI

// 更新说明 (12-01, Gemini 稿 PendingGemChangelog): what each version changed, a few plain lines each. The first time
// someone opens the window after an update it says what is new, once; the panel says so too until it has been seen.
// The sidebar's version and AuthBaton → 更新记录… show every version again.
struct ReleaseNote: Identifiable {
    struct Item: Identifiable {
        let title: String
        let detail: String
        var id: String { title }
    }
    let version: String
    let month: Int
    let day: Int
    let items: [Item]
    var id: String { version }
    var date: String { "\(month)月\(day)日" }
}

enum Changelog {
    // Newest first. Three to five lines a version: the change, then what it does for you; no technical detail.
    static let notes: [ReleaseNote] = [
        ReleaseNote(version: "0.55.1", month: 1, day: 2, items: [
            .init(title: "自动接力会避开 Fable 已用完的账号",
                  detail: "在终端的 Claude Code 里用 Fable 时，自动接力会换到 Fable 还有额度的账号。之前要另外装插件才会这样。"),
            .init(title: "撞到用量限额后更快换号",
                  detail: "终端里的 Claude Code 提示额度用完后，AuthBaton 大约 15 秒内就去查额度，再按你的规则处理。之前最多要等将近 5 分钟。"),
        ]),
        ReleaseNote(version: "0.55.0", month: 1, day: 1, items: [
            .init(title: "可以管理 Grok 账号",
                  detail: "支持官方 Grok Build CLI：添加账号、查额度、手动换号、看用量，也能转到个人云端续期。Grok 没有自动接力。"),
            .init(title: "账号页显示 Antigravity 额度",
                  detail: "有 Antigravity 账号时，账号页会显示在用账号的 5 小时和 7 天额度，点刷新也会一起查询。"),
            .init(title: "认得新版 Antigravity 的登录",
                  detail: "新版 Antigravity 桌面换了保存登录的位置，之前会认不出，换号也不生效。几台 Mac 同步了 Antigravity 账号的话，请一起更新。"),
            .init(title: "换成官方图标",
                  detail: "Codex 用 ChatGPT 的标志，Claude 和 Antigravity 用各自的官方标志。"),
        ]),
        ReleaseNote(version: "0.54.1", month: 12, day: 30, items: [
            .init(title: "额度用完后换个账号接着做",
                  detail: "有别的账号可换时，Claude Code 不再因为额度用完提前收尾，换号后接着做。开了无感换号的话，在 Claude 页点「更新插件」后才生效。"),
            .init(title: "重新登录后很快能看到额度",
                  detail: "云端续期的账号重新登录后，会马上重新查询额度，不用再等几分钟。"),
            .init(title: "登录失效时提示重新登录",
                  detail: "登录失效导致查不到额度时，账号上会写「登录已失效，需重新登录」。"),
            .init(title: "云端续期的账号也会提醒登录快到期",
                  detail: "Claude 登录到期前 3 天会提醒，和本机续期的账号一样。之前要等续期失败才知道。"),
        ]),
        ReleaseNote(version: "0.54.0", month: 12, day: 28, items: [
            .init(title: "新增设置页",
                  detail: "点侧栏最下面的「设置」，或按 ⌘, 打开。可以让 AuthBaton 登录 Mac 时启动，也可以改重置卡到期前几天提醒。"),
            .init(title: "菜单栏能同时显示两个工具的额度",
                  detail: "在设置里选一两个工具，左右顺序自己定。不想看百分号、不想让面板一碰就展开，也都能关掉。"),
            .init(title: "新装后能正常连上服务",
                  detail: "之前第一次安装 AuthBaton，可能一直提示「无法连接本地认证服务」。装上这一版就能恢复。"),
            .init(title: "Claude 桌面里的 Code 换号更完整",
                  detail: "新版 Claude Code 有些请求之前没跟着换号。在 Claude 页点「更新插件」后，这些请求也会一起换。"),
            .init(title: "打开 ChatGPT 更稳",
                  detail: "修复 ChatGPT 偶尔启动失败的问题。ChatGPT 的 Dot 在运行时，也能照常换号和自动接力。"),
        ]),
        ReleaseNote(version: "0.53.5", month: 12, day: 25, items: [
            .init(title: "排序会看重置卡到期时间",
                  detail: "卡比周额度更早到期时，自动排序会先用这个账号，免得用卡时剩下的额度作废。"),
            .init(title: "见底时先用快到期的重置卡",
                  detail: "卡等下去也不会更有用时，账号一见底就用卡，不换号。每次见底仍最多用一张。"),
            .init(title: "Codex 用卡不划算时不自动用",
                  detail: "Codex 用卡会把周重置推到 7 天后。快到期的卡如果用了反而少额度，就让它过期，并写明原因。"),
            .init(title: "「只换号」也会用快到期的重置卡",
                  detail: "平时见底仍然只换号。卡快到期、不用就作废时，才会自动用掉。Antigravity 也一样。"),
        ]),
        ReleaseNote(version: "0.53.4", month: 12, day: 24, items: [
            .init(title: "额度查询失败后更快恢复",
                  detail: "重启电脑或代理线路不稳时，额度查询可能会失败。现在约 30 秒后就自动重试，不用再等 5 分钟。"),
            .init(title: "写明失败原因和重试时间",
                  detail: "查不到额度时，账号上会写「网络连接失败」和多久后重试。之前查到的额度会先留着。"),
        ]),
        ReleaseNote(version: "0.53.3", month: 12, day: 24, items: [
            .init(title: "额度用完前就换号",
                  detail: "在 Claude 桌面里用 Claude Code 时，每次回复都会更新额度，到了见底线就换号。额度查询被限流时也一样。"),
            .init(title: "刷新按钮会重新查询额度",
                  detail: "点右上角的刷新，会重新查询这一页账号的额度。查询被限流时，会写明几分钟后重试。"),
            .init(title: "快见底时少查几次",
                  detail: "额度快用完时不再频繁查询，减少被限流的情况。"),
        ]),
        ReleaseNote(version: "0.53.2", month: 12, day: 22, items: [
            .init(title: "两个账号不再来回切换",
                  detail: "Claude Code 额度紧张时换走的账号会留作备用。等它的周额度快重置，或在用账号见底时才换回去。"),
            .init(title: "刚回满的账号马上算进来",
                  detail: "5 小时额度刚重置、还没查到新额度的账号也会计入可用额度，不再因为漏算而提前换号。"),
            .init(title: "重启后仍记得用过 Fable",
                  detail: "AuthBaton 重启后，不会先换回 Fable 额度已见底的账号，再马上换走。"),
        ]),
        ReleaseNote(version: "0.53.1", month: 12, day: 22, items: [
            .init(title: "换号后不再误用桌面登录",
                  detail: "选中的 Code 账号需要重新登录时，请求会交给队列里的可用账号。没有可用账号就停下，不再用 Claude 桌面上登录的其他账号。"),
            .init(title: "登录暂时读不到时先等几秒",
                  detail: "账号刚续期或登录一时读不到时，Claude 桌面的 Code 会话会先等新的登录，等不到再交给队列里的可用账号。"),
            .init(title: "请求没完成时说明原因",
                  detail: "在 Claude 页点「更新插件」后，请求没完成时会写明是哪个账号、什么原因、该怎么办。"),
        ]),
        ReleaseNote(version: "0.53.0", month: 12, day: 21, items: [
            .init(title: "为接力保留备用额度",
                  detail: "Claude Code 自动排序时，如果剩余额度不多，周额度又来得及用完，接力会优先用周额度较多的账号，尽量留一个备用。"),
            .init(title: "一眼看清几点回满",
                  detail: "Codex、Claude 和 Antigravity 都会显示具体的回满时间。最后一小时，在用卡片有空间时还会显示剩余分钟数。"),
            .init(title: "修正 Codex 长上下文花费估算",
                  detail: "对适用的模型，单次请求的输入超过 272,000 个 token 时，按长上下文价格估算 API 花费。保留的请求明细也会重新计算。"),
        ]),
        ReleaseNote(version: "0.52.0", month: 12, day: 19, items: [
            .init(title: "分开提醒两份登录",
                  detail: "Claude Code 登录快到期时，在账号卡上显示剩余天数。桌面登录单独提醒，更新一边不会清掉另一边的提示。"),
            .init(title: "区分桌面登录状态",
                  detail: "桌面登录较久但 Code 仍可用时，可以查看如何更新。确认无法启动新会话时，才提示去 Claude 桌面重新登录。"),
            .init(title: "接力队列更好读",
                  detail: "Claude 周额度达到见底线时，队列直接显示回满时间。鼠标停留片刻才展开接力预览，移开后更快收起。"),
            .init(title: "按额度窗口安排查询",
                  detail: "接力会分别考虑各个额度窗口的消耗速度。菜单栏里的长来源名称也会收在面板内。"),
        ]),
        ReleaseNote(version: "0.51.1", month: 12, day: 17, items: [
            .init(title: "减少后台重复检查",
                  detail: "Codex 桌面连接稳定时，AuthBaton 会减少查找桌面进程的次数。"),
            .init(title: "按需核对外部账号",
                  detail: "外部账号和登录状态没有变化时，沿用上次的核对结果。"),
            .init(title: "减少不必要的刷新",
                  detail: "只有网络状态变化时，Codex 和 Claude 页的账号卡片不再跟着刷新。"),
        ]),
        ReleaseNote(version: "0.51.0", month: 12, day: 17, items: [
            .init(title: "移出在用账号时自动换号",
                  detail: "开启自动接力后，移出在用账号时会先尝试换到队列里的可用账号。"),
            .init(title: "手动换到 Code 后也能接力",
                  detail: "开启自动接力后，手动换上的队列外账号用完额度时，Claude Code 会尝试换回队列里的可用账号。原账号仍留在队列外。"),
            .init(title: "多个任务同时遇到限流",
                  detail: "在 Claude 页点「更新插件」后，Claude 桌面的多个 Code 任务换号时会一起跳过已被限流的账号。"),
            .init(title: "从自动接力开关看用量",
                  detail: "开关上的流光随最近一分钟的用量变速，空闲时停转。"),
            .init(title: "预热更省资源",
                  detail: "后台预热会沿用上次的作息分析结果，减少重复计算。"),
        ]),
        ReleaseNote(version: "0.50.0", month: 12, day: 16, items: [
            .init(title: "账号卡片原地展开",
                  detail: "点接力队列里账号右侧的箭头，卡片就在这一行展开。展开到一半也能收起。"),
            .init(title: "在队列上方查看下一个账号",
                  detail: "把鼠标移到提示条上，或按 Tab 聚焦，就能查看下一个账号的额度和回满时间，也可以点「提前换」。"),
            .init(title: "看清哪些账号还能接力",
                  detail: "界面采用海蓝青配色。见底的额度变灰，整队见底时用琥珀色提示。有可用的队列外账号时，可以点「手动换上」。"),
            .init(title: "拖动时看清新顺位",
                  detail: "在「紧凑」视图里拖动账号，相邻账号会让出位置，松手前就能看清新顺序。"),
            .init(title: "切换选项更连贯",
                  detail: "切换侧栏、Claude 账号标签或用量指标时，选中项的背景会滑到新位置。在 macOS 开启「减弱动态效果」后，背景改为淡入淡出。"),
        ]),
        ReleaseNote(version: "0.49.3", month: 12, day: 16, items: [
            .init(title: "移出接力后仍能找到账号",
                  detail: "Claude Chat 或 Code 正在用的账号移出接力后，也会列在「不参与自动接力」里。点「加入接力」即可重新加入。"),
            .init(title: "排序说明不再被遮挡",
                  detail: "自动排序时，把鼠标停在账号上就能看全排序说明。下方空间不足时，说明会显示在账号上方。"),
            .init(title: "小窗口里也能看全操作",
                  detail: "接力队列较窄时，额度另起一行。在 Claude 账号详情页顶部，可以左右滚动查看其他账号。"),
            .init(title: "用量图的提示不会被裁掉",
                  detail: "滚动页面后，把鼠标停在用量图上仍能看全各项用量和合计。"),
        ]),
        ReleaseNote(version: "0.49.2", month: 12, day: 16, items: [
            .init(title: "账号邮箱可以直接复制了",
                  detail: "在账号卡片或 Claude Code 重新登录窗口里拖选邮箱，按 ⌘C 复制。邮箱用作账号名称时也能拖选。"),
            .init(title: "拖选邮箱不会改变接力顺序",
                  detail: "要调整接力队列的顺序，拖动头像或左侧的六个点。中途切到其他窗口会取消这次拖动。"),
            .init(title: "点邮箱旁的箭头打开菜单",
                  detail: "在「账号」和「执行记录」里，账号名称是邮箱时，点右侧箭头就能换号或筛选记录。"),
        ]),
        ReleaseNote(version: "0.49.1", month: 12, day: 15, items: [
            .init(title: "重新登录 Claude Code 时核对账号",
                  detail: "在本机重新登录时，窗口会显示目标账号的邮箱和套餐，方便你在浏览器里核对。"),
            .init(title: "选错账号或组织时有提示",
                  detail: "原登录不会被覆盖。如果授权的是列表中的另一个账号，也不会再提示你重复添加。"),
        ]),
        ReleaseNote(version: "0.49.0", month: 12, day: 14, items: [
            .init(title: "Codex 账号能看积分余额了",
                  detail: "账号卡片和菜单栏面板分开显示积分和套餐额度。套餐用完后，有可用积分就把余额放大显示。"),
            .init(title: "换号前先用积分",
                  detail: "在自动接力队列里点开账号的见底规则，打开「换号前优先使用积分」。每个账号都能单独设置，默认关闭。"),
            .init(title: "想留着重置卡就选「只换号」",
                  detail: "开启积分优先后，选「只换号」就会在积分用完后再换号。这个开关只管换号，关闭后继续使用仍可能扣积分。"),
        ]),
        ReleaseNote(version: "0.48.3", month: 12, day: 12, items: [
            .init(title: "Dock 里不再多出 CodexCLI",
                  detail: "开启热切换后，Codex 服务在后台运行，Dock 里只显示桌面应用的图标。"),
            .init(title: "退出桌面时一并关闭",
                  detail: "后台服务随 Codex 桌面退出，不会添加登录项。"),
            .init(title: "等任务结束再重开一次",
                  detail: "升级后如果看到「需重新打开」，请在 Codex 页点「重新打开桌面」。"),
        ]),
        ReleaseNote(version: "0.48.2", month: 12, day: 12, items: [
            .init(title: "Codex 控制其他应用时的权限提示",
                  detail: "开启热切换后，Codex 任务需要控制其他应用时，权限弹窗会显示 ChatGPT。"),
            .init(title: "等任务结束再重开一次",
                  detail: "如果看到「需重新打开」，请在 Codex 页点「重新打开桌面」。"),
            .init(title: "已有授权保持不变",
                  detail: "即使已给桌面版授权，macOS 也可能再次询问。"),
        ]),
        ReleaseNote(version: "0.48.1", month: 12, day: 12, items: [
            .init(title: "Codex 自动接管当前账号",
                  detail: "开启热切换后，桌面和本机默认登录的账号与工作区一致，且账号已添加到 AuthBaton，就不用再点「接管桌面」。"),
            .init(title: "有任务时自动等待",
                  detail: "桌面空闲后再接管，不会打断正在运行或等待你确认的任务。"),
            .init(title: "保留你刚换上的账号",
                  detail: "在 Codex 里换了账号后，AuthBaton 不会把你切回上次选中的账号。"),
        ]),
        ReleaseNote(version: "0.48.0", month: 12, day: 12, items: [
            .init(title: "Codex 热切换无需调试模式",
                  detail: "桌面还没连上时，等任务结束后到 Codex 页点一次「重新打开桌面」。"),
            .init(title: "换号后在原会话继续",
                  detail: "自动接力会先暂停运行中的任务，换号后在原会话开始新一轮回复。桌面窗口可能会重新打开。"),
            .init(title: "账号不一致时会提醒你",
                  detail: "桌面登录账号与上次选中的不一致时，AuthBaton 会暂停自动接管，不再把上次选中的账号标为「桌面在用」。"),
        ]),
        ReleaseNote(version: "0.47.8", month: 12, day: 12, items: [
            .init(title: "Codex 桌面又能热切换了",
                  detail: "修复了新版 Codex 桌面以调试模式重新打开后，AuthBaton 仍然连不上的问题。"),
            .init(title: "登录续期时保留当前窗口",
                  detail: "Codex 桌面请求续期时，AuthBaton 直接更新登录状态，不再为此刷新窗口。"),
            .init(title: "升级后怎么连接",
                  detail: "如果看到「需重新打开」，等手头的任务结束后，到 Codex 页点一次「以调试模式重新打开」。"),
        ]),
        ReleaseNote(version: "0.47.7", month: 12, day: 12, items: [
            .init(title: "登录续期时，终端里的对话不再中断",
                  detail: "由个人云端或外部来源续期的账号，那边刚续期后的一分钟内，终端里的 Claude Code 可能报「OAuth token revoked · Please run /login」，这一轮对话就停了（其实不用重新登录）。现在会马上把新登录同步到这台 Mac，这一轮照常继续。"),
            .init(title: "这项修复靠无感换号插件",
                  detail: "没开 Code 无感换号的不生效。开着的话，Claude 页会提醒你更新插件；更新要再输一次管理员密码，更新后才生效。"),
        ]),
        ReleaseNote(version: "0.47.6", month: 12, day: 11, items: [
            .init(title: "在用旁的下一个号不再跳位",
                  detail: "以前每 5 分钟刷新额度的那一两秒里，在用旁显示的下一个号会变成队列里更靠后的号；赶上这时换号，也会跳过本该接手的号。现在会提前把额度查好。"),
            .init(title: "Chrome 登录同步一次只做一件事",
                  detail: "两次切换赶在一起，或切换时在扩展弹窗里点了清空，以前可能留下两个号混在一起的登录。现在按顺序一件件做，连不上 claude.ai 时也会直接说明。新版扩展要重启 Chrome，或在 Chrome 的扩展程序页点「重新加载」后才用上。"),
            .init(title: "无感换号插件有新版本",
                  detail: "修了一处平时感觉不到的小问题。Claude 页会提醒你更新，更新时要输一次管理员密码。"),
        ]),
        ReleaseNote(version: "0.47.5", month: 12, day: 11, items: [
            .init(title: "一轮见底不会多用一张重置卡",
                  detail: "「先重置」的账号用过卡还是见底，接着换号又没换成时，以前过一分钟可能再用一张。现在同一轮见底最多用一张。"),
            .init(title: "Antigravity 重新登录后，新登录不会再丢",
                  detail: "给桌面正在用的号重新登录，以前新登录可能在下次换号或重启后被旧的盖回去，又要重新登录。现在新登录会同时交给桌面。"),
            .init(title: "转到云端、转回本机时，其他账号照常续期",
                  detail: "以前赶上这几种操作（从认证中心移除、配对也算），刚好该检查的账号会被标成「需处理」，之后不再自动检查和续期，要手动点一次「检查」才恢复。"),
            .init(title: "切 Wi-Fi 超时不再删掉记住的密码",
                  detail: "以前加入 Wi-Fi 超时也会提示「密码不对」并删掉记住的密码。现在只有密码真的被拒才删。"),
            .init(title: "还修了二十多处小问题",
                  detail: "比如「队列里都见底了」只在真的都见底时出现；改完见底线紧接着改别的规则，后改的不会被改回去；12 小时制下执行记录的时间不再读错。"),
        ]),
        ReleaseNote(version: "0.47.4", month: 12, day: 10, items: [
            .init(title: "登录续期时，桌面 Code 的对话不再中断",
                  detail: "以前账号的登录刚续期的那一两秒里，Claude 桌面的 Code 对话可能报「OAuth access token has been revoked」然后停下。现在会等新登录到了再接着发；开着自动接力时，实在等不到就换同 Team 的下一个号。"),
            .init(title: "无感换号插件要更新一次",
                  detail: "这次的修复有一部分在插件里。Claude 页会提醒你更新，要再输一次管理员密码。"),
        ]),
        ReleaseNote(version: "0.47.3", month: 12, day: 9, items: [
            .init(title: "换号后 Claude Code 的会话照常继续",
                  detail: "新版 Claude Code 发现登录换成了另一个账号时，可能停下正在跑的回复，问这个会话属于谁。现在换号前，AuthBaton 会在 Claude Code 的设置里替你关掉这个提问。"),
        ]),
        ReleaseNote(version: "0.47.2", month: 12, day: 9, items: [
            .init(title: "Antigravity 查额度、换号时显示进度",
                  detail: "查额度时刷新按钮和卡片转圈；换号时页头写正在换到哪个号，「换上」变成「正在换…」。"),
            .init(title: "换号后提示 Antigravity 窗口要等一会儿",
                  detail: "新对话马上用新号，但 Antigravity 窗口里显示的账号最多 10 分钟后才更新，想马上看在窗口里按 ⌘R。"),
        ]),
        ReleaseNote(version: "0.47.1", month: 12, day: 9, items: [
            .init(title: "外部来源的 Antigravity 号能换上了",
                  detail: "设成「可换上本机」的外部 Antigravity 号，在接力队列里也有「换上」了。"),
        ]),
        ReleaseNote(version: "0.47.0", month: 12, day: 9, items: [
            .init(title: "外部账号来源里的 Antigravity 号",
                  detail: "显示在 Antigravity 页，默认「只看」，额度是来源读的。设成「可用重置卡」或「可换上本机」，这台 Mac 就拿到整份登录，能查额度、用卡；「可换上本机」还能换上、进接力。改回「只看」就删掉本机这份。"),
            .init(title: "桌面正在用的 Antigravity 号也能移除",
                  detail: "移除后桌面退出登录。从认证中心移除的号，别的 Mac 也会删掉自己的那份。"),
        ]),
        ReleaseNote(version: "0.46.0", month: 12, day: 9, items: [
            .init(title: "Antigravity 账号也能同步到个人云端",
                  detail: "在账号的「…」里选「同步到云端」，配对的其他 Mac 会自动加上这个账号，不用再登录。云端只保存登录，每台 Mac 的 Antigravity 自己续期。"),
            .init(title: "缓存命中率多一位小数",
                  detail: "用量页的缓存命中率精确到小数点后一位，比如 95.7%。"),
        ]),
        ReleaseNote(version: "0.45.0", month: 12, day: 9, items: [
            .init(title: "侧栏多了「用量」",
                  detail: "看 Claude Code、Codex、Antigravity 每天用了多少、按 API 价折成多少钱，能按账号、模型分开看，也能点开每一次请求。侧栏右边是今天的花费。"),
            .init(title: "用量从这一版开始分账号",
                  detail: "以前的 Claude 和 Antigravity 用量分不出是哪个号，记在「未知账号」里；Codex 的会话自带账号，以前的也能分开。"),
            .init(title: "价格表自己更新",
                  detail: "常用模型的价格每 6 小时更新一次；没有价格的模型，在价格表里补上后，以前的用量也会重算。"),
        ]),
        ReleaseNote(version: "0.44.1", month: 12, day: 8, items: [
            .init(title: "Gemini 周额度快用完时，照样显示 5 小时",
                  detail: "Antigravity 账号的 Gemini 周额度剩不到 1% 时，以前会被当成用完，卡片上只写什么时候回满；现在 5 小时额度照常显示，周额度写剩 1%。"),
        ]),
        ReleaseNote(version: "0.44.0", month: 12, day: 8, items: [
            .init(title: "右击账号就能打开菜单",
                  detail: "在账号的行或卡片上右击，弹出和「…」一样的菜单，不用再点「…」。"),
            .init(title: "Antigravity 的自动接力只看 Gemini",
                  detail: "见底、换号和预热都只看 Gemini 的额度。Claude 与 GPT 模型的额度收成一行，点开才显示，用完也不换号。"),
            .init(title: "Antigravity 页换成和 Codex、Claude 同一套",
                  detail: "在用卡、下一个号、队列和不参与的账号都和那两页一样；多了「提前换」和紧凑、展开两种显示，拖动改顺序后还能撤销。"),
            .init(title: "账号详情里可以直接移出自动接力",
                  detail: "Claude 账号详情的「自动接力」卡里换成了「参与自动接力」开关，关掉就从队列里移出。「下一个」的开关挪到了单独一张卡，两件事不再混在一起。"),
        ]),
        ReleaseNote(version: "0.43.0", month: 12, day: 8, items: [
            .init(title: "支持 Antigravity 桌面版",
                  detail: "侧栏多了 Antigravity：存多个 Google 账号，一键换上，桌面不用退出；每个号按模型组显示 5 小时和周额度。"),
            .init(title: "Antigravity 也能自动接力",
                  detail: "在用的模型组见底时，按你定的规则用重置卡或换到下一个号；预热默认关着，要用时在账号上打开。终端里开着 agy 时不换号，免得它把旧登录写回去。"),
            .init(title: "菜单栏也能换 Antigravity 账号",
                  detail: "菜单栏面板多了 Antigravity 的额度环和换号列表。"),
        ]),
        ReleaseNote(version: "0.42.1", month: 12, day: 7, items: [
            .init(title: "关掉自动接力后，不再自动换号",
                  detail: "以前关掉 Claude 的自动接力，桌面 Code 标签碰到额度用完时仍会换到同 Team 的其他号，Claude Code 的登录也跟着换。现在关着时会停在当前号，开着时照旧。"),
        ]),
        ReleaseNote(version: "0.42.0", month: 12, day: 5, items: [
            .init(title: "外部账号加入接力后，和本机账号一样用",
                  detail: "设为「可换上本机」并加入自动接力的外部账号，现在也会自动预热、参与 Code 无感换号、给 pi 用；点名字能打开账号详情。登录和续期仍在来源网页。"),
            .init(title: "来源续期后，本机一分钟内跟上",
                  detail: "来源每次续期，之前领到的 Access 会立刻失效。以前本机要等它快到期才重领，中间可能几小时用不了；现在一分钟内就会重领，查额度发现失效也会让来源续期。"),
        ]),
        ReleaseNote(version: "0.41.4", month: 12, day: 4, items: [
            .init(title: "用 Fable 时不再来回换号",
                  detail: "以前排在前面的号 Fable 额度见底后，停下十分钟就会换回它，再用又马上换走；现在两小时内用过 Fable，就不会换回这样的号。"),
        ]),
        ReleaseNote(version: "0.41.3", month: 12, day: 4, items: [
            .init(title: "外部账号的登录快到期时提醒你",
                  detail: "外部账号的登录还剩不到 3 天时会标出来，也算进「N 件事要处理」；点这个标记就能去来源网页重新登录。来源要求重新登录的号同样算进去。"),
            .init(title: "菜单栏面板点外面就收起",
                  detail: "以前点面板外面不会收起，得再点一次图标；现在点外面任何地方都会收起。"),
        ]),
        ReleaseNote(version: "0.41.2", month: 12, day: 3, items: [
            .init(title: "个人云端的 Access 提前失效时自动换新",
                  detail: "由个人云端续期的号，Access 有时没到期就失效，以前换上后 Codex 桌面会读不出账户；现在换号前先检查，失效就让个人云端换个新的，查额度时发现了也会换。"),
            .init(title: "换号失败时说清原因",
                  detail: "以前不管哪里出错都提示「桌面连接不可用」；现在会写明是 Access 失效，还是 Codex 桌面正在重开窗口。"),
        ]),
        ReleaseNote(version: "0.41.1", month: 12, day: 2, items: [
            .init(title: "用 FlClash 等代理时也能查额度",
                  detail: "以前打开这类系统代理后，额度查询、登录检查和续期会发不出去；现在都能正常走代理了。"),
        ]),
        ReleaseNote(version: "0.41.0", month: 12, day: 2, items: [
            .init(title: "安装前先问你",
                  detail: "新版本先在后台下载好，等你不忙的时候弹窗告诉你改了什么；点「安装并重启应用」几秒就装好，点「退出应用时安装」后 24 小时内不再提醒，期间退出就会装上。"),
            .init(title: "每小时检查一次更新",
                  detail: "以前一天查一次，现在新版本发出后一小时内就会开始下载。"),
        ]),
        ReleaseNote(version: "0.40.1", month: 12, day: 2, items: [
            .init(title: "无感换号插件要更新时会提醒你",
                  detail: "侧栏、菜单栏和 Claude 页都会提醒，点「更新插件」，输一次管理员密码就好。"),
        ]),
        ReleaseNote(version: "0.40.0", month: 12, day: 1, items: [
            .init(title: "Claude 预热默认自动，按你的作息排时间",
                  detail: "按最近几周你什么时候开始用 Claude，在开工前几小时先开 5 小时窗口，开工后不久就迎来第一次回满。"),
            .init(title: "多个账号错开预热",
                  detail: "按自动接力的顺序依次错开，回满时间也错开，不会一起见底、一起干等。"),
            .init(title: "不会提前动用备用号",
                  detail: "本周 7 天额度还没开始计时、到了见底线，或连续 3 天没用 Claude，都不发；账号详情里一句话写明为什么是这个时间。"),
            .init(title: "想固定时间也可以",
                  detail: "在「每天从几点开始」里选一个整点就行；升级后以前设的时间也会改成自动。"),
            .init(title: "新增更新说明",
                  detail: "更新后第一次打开窗口会告诉你这一版改了什么；侧栏左下角的版本号和菜单「更新记录…」随时能再看。"),
        ]),
        ReleaseNote(version: "0.39.0", month: 12, day: 1, items: [
            .init(title: "按周额度富余时间自动排序",
                  detail: "根据消耗速度和重置时间，优先使用富余时间更少的账号。Claude 默认开启自动排序，Codex 可手动开启。"),
            .init(title: "当前账号还没见底也可能提前换号",
                  detail: "开启自动接力和自动排序后，Claude Code 可以提前换号，Codex 只有在没有任务运行时才会提前换号。手动调整顺序或另选账号后，自动排序暂停 10 小时。"),
            .init(title: "重置卡留到真要用的时候",
                  detail: "周额度一天内就会自然重置、又有别的号可用时，先换号，不用掉周卡。"),
            .init(title: "新加 Claude 账号更顺手",
                  detail: "认出 Claude 桌面登录过的号，一步就能用它登录 Code；Code 无感换号默认勾上，并写明为什么要输系统密码。"),
            .init(title: "只登了 Claude 桌面时提醒补登 Code",
                  detail: "还没有 Code 账号，或 Chat 在用的号没补登时，页面、侧栏和菜单栏会提醒，免得额度和换号用不上。"),
        ]),
        ReleaseNote(version: "0.38.2", month: 12, day: 1, items: [
            .init(title: "Claude 桌面要重新登录时直接提醒",
                  detail: "桌面的 Code 标签因为登录太旧开不了会话时，Claude Chat 卡底部和菜单栏会写明，不用等发消息失败才发现。"),
            .init(title: "点一下就去重新登录",
                  detail: "「打开 Claude」把正在运行的 Claude 切到前面，在里面点「重新登录」就好；登录好后，提醒自动消失。"),
        ]),
        ReleaseNote(version: "0.38.1", month: 11, day: 29, items: [
            .init(title: "开机比代理先启动也不会卡住",
                  detail: "网络或代理一恢复，几秒内就重新检查、查额度。"),
            .init(title: "Claude 和 Codex 互不拖累",
                  detail: "一家连不上时只停这一家的后台检查，另一家照常。"),
            .init(title: "关机打断的检查会自己重来",
                  detail: "开着自动维护的号开机后自动重查，不用再手动核对。"),
            .init(title: "队列里的「N 张」可以直接点",
                  detail: "点了弹出和「用 1 张重置卡」一样的确认框。"),
        ]),
        ReleaseNote(version: "0.38.0", month: 11, day: 28, items: [
            .init(title: "Codex 和 Claude 的自动接力分开开关",
                  detail: "可以只让 Claude 自动换号、Codex 手动换，反过来也行。"),
            .init(title: "一边停下不挡另一边",
                  detail: "Codex 换号停下等你核对时，Claude 的自动接力照常进行。"),
        ]),
        ReleaseNote(version: "0.37.3", month: 11, day: 28, items: [
            .init(title: "更新一次装到最新",
                  detail: "下载好的更新在 AuthBaton 空闲、窗口和菜单栏面板都关着时自己装上，连着发两版也不用装两轮。"),
            .init(title: "适配 Codex 26.11 换号",
                  detail: "Codex 换号时会换一个窗口，现在到新窗口里确认结果，不再误报换号失败。"),
            .init(title: "Chat 在用的号也写额度",
                  detail: "Code 和桌面都在用时，队列里能看到 Chat 在用的号还剩多少。"),
            .init(title: "可以接外部账号来源",
                  detail: "在「个人云端」页用配对串连上外部凭据中心，里面的账号、额度和重置卡都会显示。"),
            .init(title: "切网只等 AI 客户端",
                  detail: "浏览器、curl 等其他程序不再挡着切换网络。"),
        ]),
        ReleaseNote(version: "0.36.0", month: 11, day: 26, items: [
            .init(title: "回满时间写到钟点",
                  detail: "以前满一天只写整天，现在写「明天 16:00 回满」「周四 16:00 回满」；不到 1 小时照旧倒计时。"),
            .init(title: "写的时间到了一定已经回满",
                  detail: "时间都往后取整；鼠标停上去能看还剩多久和完整日期。"),
        ]),
        ReleaseNote(version: "0.35.2", month: 11, day: 26, items: [
            .init(title: "自动接力搬到 Codex 页和 Claude 页",
                  detail: "「换号与重置」页撤掉了，开关、规则和执行记录都在各页的「自动接力队列」里，拖动就能调顺序。"),
            .init(title: "在用的号旁边能看到下一个",
                  detail: "鼠标停上去会弹出卡片，显示额度、重置卡，还能点「提前换」。"),
            .init(title: "桌面的登录改叫 Chat",
                  detail: "开着 Code 无感换号时，Claude 桌面自己的登录只给 Chat 和 Cowork 用，界面上就叫 Chat。"),
            .init(title: "菜单栏跟着你最后看的页面",
                  detail: "右键可以固定显示 Codex 或 Claude；鼠标停上去弹出面板，点一下钉住。"),
            .init(title: "个人云端按账号选谁续期",
                  detail: "每个账号都能选由这台 Mac 还是云端续期，在「…」菜单里切换。"),
        ]),
    ]

    // Release versions part by part, "0.40.0" after "0.39.12"; a build number or suffix does not count.
    static func compare(_ a: String, _ b: String) -> Int {
        func parts(_ version: String) -> [Int] {
            let numbers = version.split(separator: ".").prefix(3).map { Int($0.prefix { $0.isNumber }) ?? 0 }
            return numbers + Array(repeating: 0, count: 3 - numbers.count)
        }
        for (x, y) in zip(parts(a), parts(b)) where x != y { return x < y ? -1 : 1 }
        return 0
    }

    static func note(_ version: String) -> ReleaseNote? { notes.first { compare($0.version, version) == 0 } }

    // The versions after from, up to and including to, newest first; all up to to when from is unknown.
    static func between(_ from: String?, _ to: String) -> [ReleaseNote] {
        notes.filter { note in
            guard compare(note.version, to) <= 0 else { return false }
            guard let from else { return compare(note.version, to) == 0 }
            return compare(note.version, from) > 0
        }
    }
}

// When to show what changed. The version seen last is kept in UserDefaults. It shows when someone opens the window
// themselves, never in the moment an update relaunches AuthBaton on its own (12-01): the update marks that relaunch,
// and the window that comes up with it waits for the person to open it or come back to it. It counts as seen only once
// someone closes it (知道了, Esc, a click outside) or the panel's ×: a window that came up with nobody there (an update
// from a version that does not mark its relaunch) and closed again shows it next time.
@MainActor final class ChangelogModel: ObservableObject {
    static let shared = ChangelogModel()
    static let seenKey = "changelog.seen"
    // "<version>|<unix seconds>", written just before an update installs itself unattended. Only 0.40.0–0.40.1 do that;
    // later versions ask first (AppUpdater), but the relaunch into them from those two still comes unattended.
    static let quietKey = "changelog.quietRelaunch"

    enum Shown: Equatable {
        // What changed since from; nil from: someone who had AuthBaton before these notes existed.
        case update(from: String?)
        case all
    }

    var current = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? Changelog.notes[0].version
    // An update not shown yet, from the version seen before it (nil: an existing user's first notes).
    struct Pending: Equatable { let from: String? }
    @Published var pending: Pending?
    @Published var shown: Shown?
    // This launch is an update relaunching AuthBaton on its own.
    var quiet = false
    // The window is on screen, and whether someone opened it or came back to it.
    private var windowShown = false
    private var present = false
    private var leftSinceLaunch = false

    static func markQuietRelaunch(version: String) {
        UserDefaults.standard.set("\(version)|\(Date().timeIntervalSince1970)", forKey: quietKey)
    }

    // At launch, before any window.
    func launch() {
        let defaults = UserDefaults.standard
        if let mark = defaults.string(forKey: Self.quietKey) {
            defaults.removeObject(forKey: Self.quietKey)
            let parts = mark.split(separator: "|").map(String.init)
            // Only a relaunch that installed something counts; a quit that did not happen leaves the old version.
            if parts.count == 2, parts[0] != current, let at = Double(parts[1]), Date().timeIntervalSince1970 - at < 600 {
                quiet = true
                // The window may have come up before this ran.
                present = false
            }
        }
        if let seen = defaults.string(forKey: Self.seenKey) { settle(from: seen) }
    }

    // The service's first answer, when no version has been recorded yet: someone who already has accounts or has been
    // through a guide is getting these notes for the first time; a fresh install only records the version.
    func firstSight(existing: Bool) {
        guard UserDefaults.standard.string(forKey: Self.seenKey) == nil, pending == nil else { return }
        if existing { settle(from: nil) } else { record() }
    }

    private func settle(from seen: String?) {
        // The same version installed again, or an older one: nothing to say.
        if let seen, Changelog.compare(current, seen) <= 0 { return }
        guard !Changelog.between(seen, current).isEmpty else { record(); return }
        pending = Pending(from: seen)
        show()
    }

    func windowAppeared() {
        windowShown = true
        guard !quiet else { return }
        opened()
    }

    // What was up goes with the window; not closed by anyone, it is not seen and shows again next time.
    func windowGone() {
        windowShown = false
        present = false
        shown = nil
    }

    // Someone opened the window: the menu bar, the Dock, a menu command.
    func opened() {
        present = true
        show()
    }

    func resigned() { leftSinceLaunch = true }

    // Back to AuthBaton with its window up. The activation that comes with a relaunch does not count.
    func activated() {
        guard windowShown, leftSinceLaunch else { return }
        opened()
    }

    private func show() {
        guard present, shown == nil, let pending else { return }
        shown = .update(from: pending.from)
    }

    // The panel's line: open what changed now, wherever the window is.
    func showUpdate() {
        guard let pending else { return }
        shown = .update(from: pending.from)
    }

    func showAll() { shown = .all }

    // Closed by someone (知道了, 关闭, Esc, a click outside): an update not seen yet is seen now, every version included.
    func close() {
        shown = nil
        if pending != nil { record() }
    }

    // Seen (closed, or the panel's ×): the panel's line goes and it does not show again for this version.
    func record() {
        pending = nil
        let defaults = UserDefaults.standard
        if let seen = defaults.string(forKey: Self.seenKey), Changelog.compare(current, seen) <= 0 { return }
        defaults.set(current, forKey: Self.seenKey)
    }
}

// MARK: 弹框

// Over the window, centred; Esc, a click outside it and 知道了 close it.
struct ChangelogOverlay: View {
    @ObservedObject private var model = ChangelogModel.shared

    var body: some View {
        if let shown = model.shown {
            ZStack {
                Color.black.opacity(0.2)
                    .contentShape(Rectangle())
                    .onTapGesture { model.close() }
                    .accessibilityHidden(true)
                ChangelogCard(shown: shown, current: model.current, close: { model.close() }, all: { model.showAll() })
                    .padding(.vertical, 32)
            }
            .ignoresSafeArea()
            .onExitCommand { model.close() }
        }
    }
}

struct ChangelogCard: View {
    let shown: ChangelogModel.Shown
    let current: String
    let close: () -> Void
    let all: () -> Void
    // The versions in between start folded; Preview renders draw them open.
    @State var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 11) {
                BrandTile(size: 31)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.system(size: 14, weight: .bold)).foregroundStyle(Palette.ink)
                    if let subtitle { Text(subtitle).font(.system(size: 11)).foregroundStyle(Palette.ink3).monospacedDigit() }
                }
            }
            .padding(.horizontal, 20).padding(.top, 18).padding(.bottom, 14)
            Rectangle().fill(Palette.divider).frame(height: 1)
            // Long enough to run past the window, it scrolls; otherwise the card is as tall as what it says.
            ViewThatFits(in: .vertical) {
                content
                ScrollView { content }
            }
            Rectangle().fill(Palette.divider).frame(height: 1)
            HStack(spacing: 9) {
                if case .update = shown { Button("全部更新记录", action: all).buttonStyle(.pill(.link)) }
                Spacer(minLength: 0)
                Button(isUpdate ? "知道了" : "关闭", action: close)
                    .buttonStyle(.pill(.primary, height: 27))
                    .keyboardShortcut(.defaultAction)
                    // Esc.
                    .background { Button("", action: close).keyboardShortcut(.cancelAction).opacity(0).accessibilityHidden(true) }
            }
            .padding(.horizontal, 20).padding(.vertical, 12)
        }
        .frame(width: 420)
        .loopCard(radius: 15, raised: true)
    }

    private var isUpdate: Bool { if case .update = shown { true } else { false } }

    private var title: String { isUpdate ? "已更新到 \(current)" : "更新记录" }

    private var subtitle: String? {
        switch shown {
        case .update(let from):
            let line = [from.map { "从 \($0) 升级" }, Changelog.note(current)?.date].compactMap { $0 }.joined(separator: " · ")
            return line.isEmpty ? nil : line
        case .all:
            return "当前 v\(current)"
        }
    }

    @ViewBuilder private var content: some View {
        VStack(alignment: .leading, spacing: 14) {
            switch shown {
            case .update(let from):
                let range = Changelog.between(from, current)
                let main = range.first { Changelog.compare($0.version, current) == 0 }
                let skipped = range.filter { Changelog.compare($0.version, current) != 0 }
                if let main { items(main) }
                if !skipped.isEmpty { skippedBox(skipped, open: expanded || main == nil) }
            case .all:
                ForEach(Changelog.notes) { note in
                    VStack(alignment: .leading, spacing: 10) {
                        heading(note)
                        items(note)
                    }
                }
            }
        }
        .padding(.horizontal, 20).padding(.vertical, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func heading(_ note: ReleaseNote) -> some View {
        Text("\(note.version) · \(note.date)").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink2).monospacedDigit()
    }

    private func items(_ note: ReleaseNote) -> some View {
        VStack(alignment: .leading, spacing: 11) {
            ForEach(note.items) { item in
                HStack(alignment: .top, spacing: 9) {
                    Circle().fill(Palette.brand).frame(width: 5, height: 5).padding(.top, 6)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                        Text(item.detail).font(.system(size: 11)).foregroundStyle(Palette.ink2)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    // The versions in between, folded into one line until opened.
    private func skippedBox(_ notes: [ReleaseNote], open: Bool) -> some View {
        let names = notes.prefix(3).map(\.version).joined(separator: "、") + (notes.count > 3 ? "…" : "")
        return VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(.easeOut(duration: 0.18)) { expanded.toggle() } } label: {
                HStack(spacing: 6) {
                    Text("之前跳过的 \(notes.count) 个版本（\(names)）").font(.system(size: 11)).foregroundStyle(Palette.ink2)
                        .monospacedDigit().lineLimit(1)
                    Spacer(minLength: 6)
                    Text(open ? "收起" : "展开").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.deep)
                    Icon(.chevronDown, size: 9, color: Palette.deep, weight: 2.4).rotationEffect(.degrees(open ? 180 : 0))
                }
                .padding(.horizontal, 12).frame(height: 32)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if open {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(notes) { note in
                        VStack(alignment: .leading, spacing: 10) {
                            heading(note)
                            items(note)
                        }
                    }
                }
                .padding(.horizontal, 12).padding(.top, 4).padding(.bottom, 12)
            }
        }
        .loopPanel(radius: 10)
    }
}

// MARK: 菜单栏

// After an update, until it has been seen: one brand line in the panel. It opens the window on what changed; × counts as seen.
struct ChangelogHint: View {
    @ObservedObject private var model = ChangelogModel.shared
    let openWindow: () -> Void

    var body: some View {
        if model.pending != nil {
            HStack(spacing: 0) {
                Button {
                    model.showUpdate()
                    openWindow()
                } label: {
                    HStack(spacing: 8) {
                        BrandMark(color: Palette.brand).frame(width: 13, height: 13)
                        Text("已更新到 \(model.current) · 看看变了什么").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.deep)
                            .monospacedDigit().lineLimit(1)
                        Spacer(minLength: 4)
                        Icon(.chevronRight, size: 10, color: Palette.deep, weight: 2.2)
                    }
                    .padding(.leading, 10).padding(.trailing, 4).frame(height: 34)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("打开 AuthBaton 看这一版改了什么")
                Button { model.record() } label: {
                    Icon(.close, size: 10, color: Palette.ink3, weight: 2).frame(width: 28, height: 34).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("不看了")
                .accessibilityLabel("不看更新说明")
            }
            .background(Palette.wash, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.brand.opacity(0.35), lineWidth: 1))
            .padding(.top, 9)
        }
    }
}

// MARK: 侧栏

// Bottom left of the sidebar: the version in grey; the pointer on it shows 更新记录 ›, a click shows every version.
struct VersionLink: View {
    @ObservedObject private var model = ChangelogModel.shared
    @State private var hovering = false

    var body: some View {
        Button { model.showAll() } label: {
            HStack(spacing: 4) {
                Text("v\(model.current)").font(.system(size: 11)).foregroundStyle(Palette.ink3).monospacedDigit()
                Spacer(minLength: 4)
                if hovering {
                    Text("更新记录").font(.system(size: 11, weight: .medium)).foregroundStyle(Palette.deep)
                    Icon(.chevronRight, size: 9, color: Palette.deep, weight: 2.2)
                }
            }
            .padding(.horizontal, 8)
            .frame(height: 26)
            .background {
                if hovering { RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Palette.hover) }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("看每一版改了什么")
        .accessibilityLabel("更新记录，当前 v\(model.current)")
    }
}
