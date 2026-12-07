import Foundation
import SwiftUI
import WidgetKit

// MARK: - Snapshot Model

struct WidgetSnapshot: Decodable {
    struct Today: Decodable {
        let costText: String
        let costPartial: Bool?
        let tokensText: String
        let requests: Int
        let devices: Int?
        /// Today's figures not read yet (after midnight): said as such, not as a day with no use (UX-23).
        let pending: Bool?
    }
    struct BalanceItem: Decodable, Identifiable {
        let id: String
        let label: String
        let value: String
        let level: String?
    }
    struct SubscriptionItem: Decodable, Identifiable {
        let id: String
        let label: String
        let value: String
        let percent: Double?
        let level: String?
    }
    struct ToolItem: Decodable, Identifiable {
        let id: String
        let name: String
        let costText: String
        let tokensText: String
    }

    let updatedAt: Double?
    let day: String?
    /// When today ends in Starmeter's counting zone, which may not be the system's (UX-23).
    let dayEnds: Double?
    let lang: String?
    let today: Today?
    let apiBalances: [BalanceItem]?
    let subscriptions: [SubscriptionItem]?
    let tools: [ToolItem]?
}

enum SnapshotStore {
    static func load() -> WidgetSnapshot? {
        let fm = FileManager.default
        var candidates: [URL] = []
        if let pw = getpwuid(getuid()), let homePtr = pw.pointee.pw_dir {
            let realHome = URL(fileURLWithPath: String(cString: homePtr))
            candidates.append(realHome.appendingPathComponent("Library/Application Support/SwiftBarToken/widget-snapshot.json"))
        }
        candidates.append(fm.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/SwiftBarToken/widget-snapshot.json"))

        for url in candidates {
            if let data = try? Data(contentsOf: url),
               let snap = try? JSONDecoder().decode(WidgetSnapshot.self, from: data) {
                return snap
            }
        }
        return nil
    }
}

// MARK: - Focus Mode & Static Timeline Provider (Works 100% natively without Xcode AppIntents metadata)

enum WidgetFocus {
    case apiBalances
    case overview
    case subscriptions
}

struct StarmeterEntry: TimelineEntry {
    let date: Date
    let focus: WidgetFocus
    let snapshot: WidgetSnapshot?
}

struct StarmeterProvider: TimelineProvider {
    let focus: WidgetFocus

    private func previewSnapshot() -> WidgetSnapshot {
        WidgetSnapshot(
            updatedAt: Date().timeIntervalSince1970,
            day: nil,
            dayEnds: nil,
            lang: nil,
            today: .init(costText: "$6.40", costPartial: false, tokensText: "1.8M", requests: 28, devices: 1, pending: nil),
            apiBalances: [
                .init(id: "deepseek", label: "DeepSeek", value: "余额 ¥42.00", level: "normal"),
                .init(id: "kimi-api", label: "Kimi API", value: "余额 ¥18.50", level: "normal"),
                .init(id: "grok-api", label: "Grok API", value: "余额 $12.00", level: "normal"),
            ],
            subscriptions: [
                .init(id: "claude-subscription", label: "Claude 订阅", value: "本周已用 36%", percent: 36, level: "normal"),
                .init(id: "chatgpt", label: "ChatGPT 订阅", value: "本周已用 24%", percent: 24, level: "normal"),
            ],
            tools: [
                .init(id: "claude", name: "Claude", costText: "$4.10", tokensText: "1.2M"),
                .init(id: "codex", name: "ChatGPT", costText: "$2.30", tokensText: "600K"),
            ]
        )
    }

    func placeholder(in context: Context) -> StarmeterEntry {
        StarmeterEntry(date: Date(), focus: focus, snapshot: previewSnapshot())
    }

    func getSnapshot(in context: Context, completion: @escaping (StarmeterEntry) -> Void) {
        if let real = SnapshotStore.load() {
            completion(StarmeterEntry(date: Date(), focus: focus, snapshot: real))
        } else if context.isPreview {
            // Only show illustrative sample numbers inside the macOS Widget Gallery preview (`WID-4`).
            completion(placeholder(in: context))
        } else {
            completion(StarmeterEntry(date: Date(), focus: focus, snapshot: nil))
        }
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<StarmeterEntry>) -> Void) {
        let now = Date()
        let entry = StarmeterEntry(date: now, focus: focus, snapshot: SnapshotStore.load())
        let next = Calendar.current.date(byAdding: .minute, value: 5, to: now) ?? now.addingTimeInterval(300)
        completion(Timeline(entries: [entry], policy: .after(next)))
    }
}

// MARK: - Views

struct StarmeterWidgetView: View {
    @Environment(\.widgetFamily) private var family
    @Environment(\.colorScheme) private var colorScheme
    let entry: StarmeterEntry

    private var lang: String {
        if let configured = entry.snapshot?.lang, !configured.isEmpty {
            return configured
        }
        let sys = Locale.preferredLanguages.first?.lowercased() ?? ""
        if sys.hasPrefix("en") { return "en" }
        if sys.contains("hant") || sys.contains("tw") || sys.contains("hk") { return "zh-Hant" }
        return "zh"
    }

    private var isEnglish: Bool { lang == "en" }
    private var isHant: Bool { lang == "zh-Hant" }

    private func tr(_ zh: String, _ hant: String, _ en: String) -> String {
        if isEnglish { return en }
        if isHant { return hant }
        return zh
    }

    private func levelColor(_ level: String?) -> Color {
        switch level {
        case "high", "critical", "danger", "error": return .red
        case "warn", "warning", "medium": return .orange
        default: return .primary
        }
    }

    private func shortApiName(_ label: String) -> String {
        label.replacingOccurrences(of: " API", with: "")
    }

    private func shortBalance(_ value: String) -> String {
        if isEnglish {
            return value
                .replacingOccurrences(of: "余额 ", with: "")
                .replacingOccurrences(of: "本月已用 ", with: "Spent ")
                .replacingOccurrences(of: " · 刷新失败", with: " · Failed")
        }
        if isHant {
            return value
                .replacingOccurrences(of: "余额 ", with: "")
                .replacingOccurrences(of: "本月已用 ", with: "本月已用 ")
                .replacingOccurrences(of: "刷新失败", with: "重新整理失敗")
        }
        return value.replacingOccurrences(of: "余额 ", with: "")
    }

    private func shortPlanValue(_ value: String) -> String {
        if !isEnglish {
            if isHant {
                return value
                    .replacingOccurrences(of: "本周", with: "本週")
                    .replacingOccurrences(of: "小时", with: "小時")
                    .replacingOccurrences(of: "本周期", with: "本週期")
                    .replacingOccurrences(of: "余 ", with: "餘 ")
                    .replacingOccurrences(of: "额外用量剩 ", with: "額外用量剩 ")
                    .replacingOccurrences(of: "在用额外用量", with: "正在使用額外用量")
                    .replacingOccurrences(of: "按需剩 ", with: "按需剩 ")
                    .replacingOccurrences(of: "在用按需用量", with: "正在使用按需用量")
                    .replacingOccurrences(of: "刷新失败", with: "重新整理失敗")
                    .replacingOccurrences(of: "额度待同步", with: "額度待同步")
            }
            return value
        }
        // A window's name, then its share: "5 小时已用 100%", "Codex Spark已用 42.5%" (UX-23).
        return value
            .replacingOccurrences(of: "本周已用 ", with: "Week ")
            .replacingOccurrences(of: "本周期已用 ", with: "Cycle ")
            .replacingOccurrences(of: "5 小时已用 ", with: "5h ")
            .replacingOccurrences(of: #"(\S)已用 "#, with: "$1 ", options: .regularExpression)
            .replacingOccurrences(of: "已用 ", with: "")
            .replacingOccurrences(of: "额外用量剩 ", with: "Extra ")
            .replacingOccurrences(of: "在用额外用量", with: "Extra active")
            .replacingOccurrences(of: "按需剩 ", with: "On-demand ")
            .replacingOccurrences(of: "在用按需用量", with: "On-demand")
            .replacingOccurrences(of: "余 ", with: "Left ")
            .replacingOccurrences(of: "额度待同步", with: "Pending")
            .replacingOccurrences(of: " · 刷新失败", with: " · Failed")
            .replacingOccurrences(of: " · 截至 ", with: " · as of ")
    }

    private func shortPlanLabel(_ label: String) -> String {
        if isEnglish {
            return label.replacingOccurrences(of: " 订阅", with: " Plan")
        }
        return isHant ? label.replacingOccurrences(of: "订阅", with: "訂閱") : label
    }

    private func todayLocalDay() -> String {
        let fmt = DateFormatter()
        fmt.dateFormat = "yyyy-MM-dd"
        return fmt.string(from: Date())
    }

    private func isSnapshotFromToday(_ snap: WidgetSnapshot?) -> Bool {
        if let ends = snap?.dayEnds, ends > 0 {
            let now = Date().timeIntervalSince1970
            return now < ends && now >= ends - 90_000
        }
        guard let day = snap?.day, !day.isEmpty else { return true }
        return day == todayLocalDay()
    }

    private func todayTitle(_ snap: WidgetSnapshot?) -> String {
        if isSnapshotFromToday(snap) {
            return tr("今日", "今日", "Today")
        }
        if let day = snap?.day, day.count >= 10 {
            return String(day.dropFirst(5))
        }
        return tr("历史", "歷史", "Past")
    }

    private func updatedLabel(_ snap: WidgetSnapshot?) -> (String, Bool) {
        guard let ts = snap?.updatedAt, ts > 0 else { return ("", false) }
        let dt = Date(timeIntervalSince1970: ts)
        let age = Date().timeIntervalSince(dt)
        let fmt = DateFormatter()
        fmt.dateFormat = age >= 86400 ? "MM/dd" : "HH:mm"
        return (fmt.string(from: dt), age > 1800 || !isSnapshotFromToday(snap))
    }

    var body: some View {
        Group {
            if let snap = entry.snapshot {
                switch family {
                case .systemSmall:
                    smallView(snap)
                case .systemMedium:
                    mediumView(snap)
                default:
                    largeView(snap)
                }
            } else {
                emptyView
            }
        }
        .containerBackground(for: .widget) {
            if colorScheme == .dark {
                LinearGradient(
                    colors: [Color(red: 0.055, green: 0.11, blue: 0.24), Color(red: 0.03, green: 0.065, blue: 0.15)],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
            } else {
                LinearGradient(
                    colors: [Color(red: 0.96, green: 0.975, blue: 1.0), Color(red: 0.91, green: 0.94, blue: 0.99)],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
            }
        }
    }

    private var emptyView: some View {
        VStack(alignment: .leading, spacing: 8) {
            header(subtitle: nil, snap: nil)
            Spacer()
            Text(tr("打开 Starmeter 后显示", "打開 Starmeter 後顯示", "Open Starmeter to sync"))
                .font(.caption)
                .foregroundStyle(.secondary)
            Spacer()
        }
        .padding(2)
    }

    private func header(subtitle: String?, snap: WidgetSnapshot?) -> some View {
        let (stamp, stale) = updatedLabel(snap)
        return HStack(spacing: 5) {
            Image(systemName: "sparkles")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.blue)
            Text("Starmeter")
                .font(.system(size: 12, weight: .semibold))
                .lineLimit(1)
            if let sub = subtitle, !sub.isEmpty {
                Text("· \(sub)")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 2)
            if !stamp.isEmpty {
                Text(stamp)
                    .font(.system(size: 9.5, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(stale ? .orange : .secondary)
            }
        }
    }

    private func costDisplay(_ today: WidgetSnapshot.Today) -> String {
        if today.pending == true {
            return tr("读取中…", "讀取中…", "Reading…")
        }
        if today.costPartial == true {
            return tr("已知 \(today.costText)", "已知 \(today.costText)", "Known \(today.costText)")
        }
        return today.costText
    }

    @ViewBuilder
    private func smallView(_ snap: WidgetSnapshot) -> some View {
        let balances = snap.apiBalances ?? []
        let subs = snap.subscriptions ?? []
        VStack(alignment: .leading, spacing: 6) {
            switch entry.focus {
            case .apiBalances:
                header(subtitle: tr("余额", "餘額", "Balance"), snap: snap)
                if balances.isEmpty {
                    Spacer()
                    Text(tr("暂无 API 余额", "暫無 API 餘額", "No API balances"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    if let today = snap.today {
                        Text("\(todayTitle(snap)) \(costDisplay(today))")
                            .font(.system(size: 14, weight: .bold, design: .rounded))
                            .monospacedDigit()
                    }
                    Spacer()
                } else {
                    Spacer(minLength: 2)
                    ForEach(balances.prefix(4)) { item in
                        HStack(spacing: 4) {
                            Text(shortApiName(item.label))
                                .font(.system(size: 11, weight: .medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                            Spacer(minLength: 2)
                            Text(shortBalance(item.value))
                                .font(.system(size: 12, weight: .semibold, design: .rounded))
                                .monospacedDigit()
                                .foregroundStyle(levelColor(item.level))
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 0)
                }
            case .overview:
                header(subtitle: todayTitle(snap), snap: snap)
                Spacer(minLength: 2)
                if let today = snap.today {
                    Text(costDisplay(today))
                        .font(.system(size: 26, weight: .bold, design: .rounded))
                        .monospacedDigit()
                        .minimumScaleFactor(0.65)
                        .lineLimit(1)
                    Text(today.pending == true ? "" : "\(today.tokensText) · \(today.requests) \(tr("次", "次", "req"))")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                if let first = balances.first {
                    Divider().opacity(0.35)
                    HStack(spacing: 4) {
                        Text(shortApiName(first.label))
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Spacer(minLength: 2)
                        Text(shortBalance(first.value))
                            .font(.system(size: 11, weight: .semibold, design: .rounded))
                            .monospacedDigit()
                            .foregroundStyle(levelColor(first.level))
                    }
                }
            case .subscriptions:
                header(subtitle: tr("订阅", "訂閱", "Plans"), snap: snap)
                Spacer(minLength: 2)
                if subs.isEmpty {
                    Text(tr("暂无订阅读数", "暫無訂閱讀數", "No active plans"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(subs.prefix(3)) { sub in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(shortPlanLabel(sub.label))
                                    .font(.system(size: 10.5, weight: .medium))
                                    .lineLimit(1)
                                Spacer(minLength: 2)
                                Text(shortPlanValue(sub.value))
                                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                                    .monospacedDigit()
                                    .foregroundStyle(levelColor(sub.level))
                                    .lineLimit(1)
                            }
                            if let pct = sub.percent {
                                ProgressView(value: min(max(pct, 0), 100), total: 100)
                                    .tint(levelColor(sub.level) == .primary ? .blue : levelColor(sub.level))
                            }
                        }
                    }
                }
                Spacer(minLength: 0)
            }
        }
        .padding(2)
    }

    @ViewBuilder
    private func mediumView(_ snap: WidgetSnapshot) -> some View {
        let balances = snap.apiBalances ?? []
        let subs = snap.subscriptions ?? []
        VStack(alignment: .leading, spacing: 8) {
            header(
                subtitle: (snap.today?.devices ?? 1) > 1
                    ? tr("\(snap.today?.devices ?? 1) 台设备", "\(snap.today?.devices ?? 1) 台設備", "\(snap.today?.devices ?? 1) devices")
                    : todayTitle(snap),
                snap: snap
            )
            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(isSnapshotFromToday(snap) ? tr("今日 API 估算", "今日 API 估算", "Today Estimate") : "\(todayTitle(snap)) \(tr("API 估算", "API 估算", "Estimate"))")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                    if let today = snap.today {
                        Text(costDisplay(today))
                            .font(.system(size: 24, weight: .bold, design: .rounded))
                            .monospacedDigit()
                            .minimumScaleFactor(0.7)
                            .lineLimit(1)
                        Text(today.pending == true ? "…" : "\(today.tokensText) Token")
                            .font(.system(size: 11, weight: .medium, design: .rounded))
                            .foregroundStyle(.secondary)
                        Text(today.pending == true ? "" : "\(today.requests) \(tr("次请求", "次請求", "requests"))")
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: 116, alignment: .leading)

                Divider().opacity(0.35)

                VStack(alignment: .leading, spacing: 5) {
                    if entry.focus == .subscriptions && !subs.isEmpty {
                        Text(tr("订阅额度", "訂閱額度", "Plans"))
                            .font(.system(size: 10.5, weight: .medium))
                            .foregroundStyle(.secondary)
                        ForEach(subs.prefix(3)) { sub in
                            HStack(spacing: 6) {
                                Text(shortPlanLabel(sub.label))
                                    .font(.system(size: 11))
                                    .lineLimit(1)
                                Spacer(minLength: 4)
                                Text(shortPlanValue(sub.value))
                                    .font(.system(size: 11.5, weight: .semibold, design: .rounded))
                                    .monospacedDigit()
                                    .foregroundStyle(levelColor(sub.level))
                                    .lineLimit(1)
                            }
                        }
                    } else {
                        Text(tr("API 余额与花费", "API 餘額與花費", "API Balances & Spend"))
                            .font(.system(size: 10.5, weight: .medium))
                            .foregroundStyle(.secondary)
                        if balances.isEmpty {
                            Text(tr("在 Starmeter 中配置 DeepSeek / Kimi / Grok / Qoder / Claude API 后自动显示", "在 Starmeter 中配置 DeepSeek / Kimi / Grok / Qoder / Claude API 後自動顯示", "Configure DeepSeek, Kimi, Grok, Qoder or Claude API in Starmeter"))
                                .font(.system(size: 10.5))
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(balances.prefix(4)) { item in
                                HStack(spacing: 6) {
                                    Text(shortApiName(item.label))
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                    Spacer(minLength: 4)
                                    Text(shortBalance(item.value))
                                        .font(.system(size: 12, weight: .semibold, design: .rounded))
                                        .monospacedDigit()
                                        .foregroundStyle(levelColor(item.level))
                                        .lineLimit(1)
                                }
                            }
                        }
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(2)
    }

    @ViewBuilder
    private func largeView(_ snap: WidgetSnapshot) -> some View {
        let balances = snap.apiBalances ?? []
        let subs = snap.subscriptions ?? []
        let tools = snap.tools ?? []
        VStack(alignment: .leading, spacing: 10) {
            header(
                subtitle: (snap.today?.devices ?? 1) > 1
                    ? tr("合并 \(snap.today?.devices ?? 1) 台设备", "合併 \(snap.today?.devices ?? 1) 台設備", "\(snap.today?.devices ?? 1) devices")
                    : (isSnapshotFromToday(snap) ? tr("今日总览", "今日總覽", "Today") : todayTitle(snap)),
                snap: snap
            )

            if let today = snap.today {
                HStack(alignment: .firstTextBaseline) {
                    Text(costDisplay(today))
                        .font(.system(size: 30, weight: .bold, design: .rounded))
                        .monospacedDigit()
                        .minimumScaleFactor(0.7)
                    Spacer()
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(today.pending == true ? "…" : "\(today.tokensText) Token")
                            .font(.system(size: 12, weight: .semibold, design: .rounded))
                            .monospacedDigit()
                        Text(today.pending == true ? "" : "\(today.requests) \(tr("次请求", "次請求", "requests"))")
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Divider().opacity(0.35)

            VStack(alignment: .leading, spacing: 5) {
                Text(tr("API 余额与花费", "API 餘額與花費", "API Balances & Spend"))
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                if balances.isEmpty {
                    Text(tr("暂无余额接口读数", "暫無餘額接口讀數", "No API balance readings"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(balances.prefix(4)) { item in
                        HStack {
                            Text(shortApiName(item.label))
                                .font(.system(size: 12))
                                .lineLimit(1)
                            Spacer()
                            Text(shortBalance(item.value))
                                .font(.system(size: 12.5, weight: .semibold, design: .rounded))
                                .monospacedDigit()
                                .foregroundStyle(levelColor(item.level))
                        }
                    }
                }
            }

            if !subs.isEmpty {
                Divider().opacity(0.35)
                VStack(alignment: .leading, spacing: 5) {
                    Text(tr("订阅额度", "訂閱額度", "Plans"))
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)
                    ForEach(subs.prefix(3)) { sub in
                        HStack {
                            Text(shortPlanLabel(sub.label))
                                .font(.system(size: 11.5))
                                .lineLimit(1)
                            Spacer()
                            Text(shortPlanValue(sub.value))
                                .font(.system(size: 11.5, weight: .semibold, design: .rounded))
                                .monospacedDigit()
                                .foregroundStyle(levelColor(sub.level))
                        }
                    }
                }
            } else if !tools.isEmpty {
                Divider().opacity(0.35)
                VStack(alignment: .leading, spacing: 5) {
                    Text(tr("今日工具", "今日工具", "Tools Today"))
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)
                    ForEach(tools.prefix(3)) { tool in
                        HStack {
                            Text(tool.name)
                                .font(.system(size: 11.5))
                                .lineLimit(1)
                            Spacer()
                            Text("\(tool.tokensText) · \(tool.costText)")
                                .font(.system(size: 11.5, weight: .medium, design: .rounded))
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }

            Spacer(minLength: 0)
        }
        .padding(4)
    }
}

// MARK: - Three Native Widgets in Widget Gallery (Zero AppIntents metadata needed)

private func galleryText(_ zh: String, _ hant: String, _ en: String) -> String {
    let sys = Locale.preferredLanguages.first?.lowercased() ?? ""
    if sys.hasPrefix("en") { return en }
    if sys.contains("hant") || sys.contains("tw") || sys.contains("hk") { return hant }
    return zh
}

struct StarmeterBalancesWidget: Widget {
    let kind: String = "StarmeterBalancesWidget"
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: StarmeterProvider(focus: .apiBalances)) { entry in
            StarmeterWidgetView(entry: entry)
        }
        .configurationDisplayName(galleryText("Starmeter · API 余额", "Starmeter · API 餘額", "Starmeter · API Balances"))
        .description(galleryText(
            "在桌面查看 DeepSeek、Kimi、Grok、Qoder、Claude 等 API 余额与花费。",
            "在桌面查看 DeepSeek、Kimi、Grok、Qoder、Claude 等 API 餘額與花費。",
            "View DeepSeek, Kimi, Grok, Qoder, and Claude API balances & spend."
        ))
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

struct StarmeterOverviewWidget: Widget {
    let kind: String = "StarmeterOverviewWidget"
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: StarmeterProvider(focus: .overview)) { entry in
            StarmeterWidgetView(entry: entry)
        }
        .configurationDisplayName(galleryText("Starmeter · 今日总览", "Starmeter · 今日總覽", "Starmeter · Today"))
        .description(galleryText(
            "在桌面查看今日 AI Token 用量、API 等值估算与剩余余额。",
            "在桌面查看今日 AI Token 用量、API 等值估算與剩餘餘額。",
            "Track today's AI token usage, estimated API cost, and balances."
        ))
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

struct StarmeterPlansWidget: Widget {
    let kind: String = "StarmeterPlansWidget"
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: StarmeterProvider(focus: .subscriptions)) { entry in
            StarmeterWidgetView(entry: entry)
        }
        .configurationDisplayName(galleryText("Starmeter · 订阅额度", "Starmeter · 訂閱額度", "Starmeter · Plans"))
        .description(galleryText(
            "在桌面查看 ChatGPT、Claude、Cursor、Gemini 等订阅周期已用进度。",
            "在桌面查看 ChatGPT、Claude、Cursor、Gemini 等訂閱週期已用進度。",
            "Check ChatGPT, Claude, Cursor, and Gemini subscription usage."
        ))
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

@main
struct StarmeterWidgetBundle: WidgetBundle {
    var body: some Widget {
        StarmeterBalancesWidget()
        StarmeterOverviewWidget()
        StarmeterPlansWidget()
    }
}
