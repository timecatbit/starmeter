import AppIntents
import Foundation
import SwiftUI
import WidgetKit

// MARK: - Snapshot Model

struct WidgetSnapshot: Decodable {
    struct Today: Decodable {
        let costText: String
        let tokensText: String
        let requests: Int
        let devices: Int?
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
    let rangeLabel: String?
    let today: Today?
    let apiBalances: [BalanceItem]?
    let subscriptions: [SubscriptionItem]?
    let tools: [ToolItem]?
}

enum SnapshotStore {
    static let appGroupId = "group.com.timecatbit.token-monitor"

    static func load() -> WidgetSnapshot? {
        let fm = FileManager.default
        var candidates: [URL] = []
        if let groupURL = fm.containerURL(forSecurityApplicationGroupIdentifier: appGroupId) {
            candidates.append(groupURL.appendingPathComponent("widget-snapshot.json"))
        }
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

// MARK: - Widget Configuration Intent (macOS 14+)

enum WidgetFocus: String, AppEnum {
    case apiBalances
    case overview
    case subscriptions

    static var typeDisplayRepresentation = TypeDisplayRepresentation(name: "展示内容")
    static var caseDisplayRepresentations: [WidgetFocus: DisplayRepresentation] = [
        .apiBalances: DisplayRepresentation(title: "API 剩余金额"),
        .overview: DisplayRepresentation(title: "今日总览 + API 余额"),
        .subscriptions: DisplayRepresentation(title: "订阅额度"),
    ]
}

struct StarmeterWidgetConfigIntent: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "配置 Starmeter 小组件"
    static var description = IntentDescription("选择桌面小组件优先展示 API 剩余金额、今日总览还是订阅额度。")

    @Parameter(title: "展示焦点", default: .apiBalances)
    var focus: WidgetFocus
}

struct RefreshStarmeterWidgetIntent: AppIntent {
    static var title: LocalizedStringResource = "刷新 Starmeter 小组件"
    func perform() async throws -> some IntentResult {
        WidgetCenter.shared.reloadTimelines(ofKind: "StarmeterWidget")
        return .result()
    }
}

// MARK: - Timeline Provider

struct StarmeterEntry: TimelineEntry {
    let date: Date
    let focus: WidgetFocus
    let snapshot: WidgetSnapshot?
}

struct StarmeterProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> StarmeterEntry {
        StarmeterEntry(
            date: Date(),
            focus: .apiBalances,
            snapshot: WidgetSnapshot(
                updatedAt: Date().timeIntervalSince1970,
                rangeLabel: "今天",
                today: .init(costText: "$6.40", tokensText: "1.8M", requests: 28, devices: 1),
                apiBalances: [
                    .init(id: "deepseek-api", label: "DeepSeek API", value: "余额 ¥42.00", level: "normal"),
                    .init(id: "kimi-api", label: "Kimi API", value: "余额 ¥18.50", level: "normal"),
                    .init(id: "grok-api", label: "Grok API", value: "余额 $12.00", level: "normal"),
                ],
                subscriptions: [
                    .init(id: "claude", label: "Claude 订阅", value: "本周已用 36%", percent: 36, level: "normal"),
                    .init(id: "chatgpt", label: "ChatGPT 订阅", value: "本周已用 24%", percent: 24, level: "normal"),
                ],
                tools: [
                    .init(id: "claude", name: "Claude", costText: "$4.10", tokensText: "1.2M"),
                    .init(id: "codex", name: "ChatGPT", costText: "$2.30", tokensText: "600K"),
                ]
            )
        )
    }

    func snapshot(for configuration: StarmeterWidgetConfigIntent, in context: Context) async -> StarmeterEntry {
        if let real = SnapshotStore.load() {
            return StarmeterEntry(date: Date(), focus: configuration.focus, snapshot: real)
        }
        return placeholder(in: context)
    }

    func timeline(for configuration: StarmeterWidgetConfigIntent, in context: Context) async -> Timeline<StarmeterEntry> {
        let now = Date()
        let entry = StarmeterEntry(date: now, focus: configuration.focus, snapshot: SnapshotStore.load())
        let next = Calendar.current.date(byAdding: .minute, value: 5, to: now) ?? now.addingTimeInterval(300)
        return Timeline(entries: [entry], policy: .after(next))
    }
}

// MARK: - Views

struct StarmeterWidgetView: View {
    @Environment(\.widgetFamily) private var family
    @Environment(\.colorScheme) private var colorScheme
    let entry: StarmeterEntry

    private var isEnglish: Bool {
        Locale.preferredLanguages.first?.lowercased().hasPrefix("en") == true
    }

    private func tr(_ zh: String, _ en: String) -> String { isEnglish ? en : zh }

    private func levelColor(_ level: String?) -> Color {
        switch level {
        case "high", "critical", "error": return .red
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
                .replacingOccurrences(of: "本月已用 ", with: "Mo ")
        }
        return value.replacingOccurrences(of: "余额 ", with: "")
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
            header(subtitle: nil)
            Spacer()
            Text(tr("打开 Starmeter 后显示", "Open Starmeter to sync"))
                .font(.caption)
                .foregroundStyle(.secondary)
            Spacer()
        }
        .padding(2)
    }

    private func header(subtitle: String?) -> some View {
        HStack(spacing: 5) {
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
            Button(intent: RefreshStarmeterWidgetIntent()) {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
        }
    }

    @ViewBuilder
    private func smallView(_ snap: WidgetSnapshot) -> some View {
        let balances = snap.apiBalances ?? []
        let subs = snap.subscriptions ?? []
        VStack(alignment: .leading, spacing: 6) {
            switch entry.focus {
            case .apiBalances:
                header(subtitle: tr("余额", "Balance"))
                if balances.isEmpty {
                    Spacer()
                    Text(tr("暂无 API 余额", "No API balances"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    if let today = snap.today {
                        Text("\(tr("今日", "Today")) \(today.costText)")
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
            case .subscriptions:
                header(subtitle: tr("订阅", "Plans"))
                if subs.isEmpty {
                    Spacer()
                    Text(tr("暂无订阅额度", "No plan limits"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                } else {
                    Spacer(minLength: 2)
                    ForEach(subs.prefix(3)) { item in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(item.label.replacingOccurrences(of: " 订阅", with: ""))
                                    .font(.system(size: 10.5, weight: .medium))
                                    .lineLimit(1)
                                Spacer(minLength: 2)
                                Text(item.value)
                                    .font(.system(size: 10.5, weight: .semibold))
                                    .monospacedDigit()
                                    .foregroundStyle(levelColor(item.level))
                                    .lineLimit(1)
                            }
                            if let pct = item.percent {
                                ProgressView(value: min(100, max(0, pct)), total: 100)
                                    .tint(levelColor(item.level) == .primary ? .blue : levelColor(item.level))
                            }
                        }
                    }
                    Spacer(minLength: 0)
                }
            case .overview:
                header(subtitle: snap.rangeLabel)
                Spacer(minLength: 2)
                if let today = snap.today {
                    Text(today.costText)
                        .font(.system(size: 24, weight: .bold, design: .rounded))
                        .monospacedDigit()
                        .minimumScaleFactor(0.75)
                        .lineLimit(1)
                    Text("\(today.tokensText) Token · \(today.requests)\(tr(" 次", " req"))")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        .lineLimit(1)
                }
                Spacer(minLength: 2)
                if let first = balances.first {
                    HStack {
                        Text(shortApiName(first.label))
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Text(shortBalance(first.value))
                            .font(.system(size: 11, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(levelColor(first.level))
                    }
                }
            }
        }
        .padding(2)
    }

    @ViewBuilder
    private func mediumView(_ snap: WidgetSnapshot) -> some View {
        let balances = snap.apiBalances ?? []
        let subs = snap.subscriptions ?? []
        VStack(alignment: .leading, spacing: 8) {
            header(subtitle: snap.rangeLabel)
            HStack(alignment: .top, spacing: 14) {
                // Left column: Today summary
                VStack(alignment: .leading, spacing: 4) {
                    Text(tr("API 等值估算", "API Estimate"))
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                    Text(snap.today?.costText ?? "—")
                        .font(.system(size: 24, weight: .bold, design: .rounded))
                        .monospacedDigit()
                        .minimumScaleFactor(0.75)
                        .lineLimit(1)
                    if let today = snap.today {
                        Text("\(today.tokensText) Token")
                            .font(.system(size: 11.5, weight: .medium))
                            .monospacedDigit()
                        Text("\(today.requests) \(tr("次请求", "requests"))")
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: 120, alignment: .leading)

                Divider().opacity(0.35)

                // Right column: API Remaining Balances (or Subscriptions if configured)
                VStack(alignment: .leading, spacing: 5) {
                    if entry.focus == .subscriptions && !subs.isEmpty {
                        Text(tr("订阅额度", "Subscriptions"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(.secondary)
                        ForEach(subs.prefix(3)) { item in
                            HStack(spacing: 6) {
                                Text(item.label.replacingOccurrences(of: " 订阅", with: ""))
                                    .font(.system(size: 11, weight: .medium))
                                    .lineLimit(1)
                                Spacer(minLength: 2)
                                Text(item.value)
                                    .font(.system(size: 11, weight: .semibold))
                                    .monospacedDigit()
                                    .foregroundStyle(levelColor(item.level))
                                    .lineLimit(1)
                            }
                        }
                    } else {
                        Text(tr("API 剩余金额", "API Balances"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(.secondary)
                        if balances.isEmpty {
                            Text(tr("配置 DeepSeek / Kimi / Grok / Qoder / Claude API 后在此显示余额", "Configure API keys with balance support to display here"))
                                .font(.system(size: 10.5))
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                        } else {
                            ForEach(balances.prefix(4)) { item in
                                HStack(spacing: 6) {
                                    Text(shortApiName(item.label))
                                        .font(.system(size: 11.5, weight: .medium))
                                        .lineLimit(1)
                                    Spacer(minLength: 2)
                                    Text(shortBalance(item.value))
                                        .font(.system(size: 11.5, weight: .semibold, design: .rounded))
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
            header(subtitle: snap.rangeLabel)
            HStack(spacing: 14) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(tr("API 估算", "Estimate")).font(.system(size: 10)).foregroundStyle(.secondary)
                    Text(snap.today?.costText ?? "—").font(.system(size: 20, weight: .bold, design: .rounded)).monospacedDigit()
                }
                Spacer()
                VStack(alignment: .center, spacing: 2) {
                    Text("Token").font(.system(size: 10)).foregroundStyle(.secondary)
                    Text(snap.today?.tokensText ?? "—").font(.system(size: 18, weight: .semibold, design: .rounded)).monospacedDigit()
                }
                Spacer()
                VStack(alignment: .trailing, spacing: 2) {
                    Text(tr("请求", "Requests")).font(.system(size: 10)).foregroundStyle(.secondary)
                    Text("\(snap.today?.requests ?? 0)").font(.system(size: 18, weight: .semibold, design: .rounded)).monospacedDigit()
                }
            }

            Divider().opacity(0.35)

            VStack(alignment: .leading, spacing: 5) {
                Text(tr("API 剩余金额", "API Balances"))
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                if balances.isEmpty {
                    Text(tr("暂无余额读数", "No API balances yet")).font(.caption).foregroundStyle(.secondary)
                } else {
                    ForEach(balances.prefix(4)) { item in
                        HStack {
                            Text(shortApiName(item.label)).font(.system(size: 12, weight: .medium))
                            Spacer()
                            Text(shortBalance(item.value))
                                .font(.system(size: 12, weight: .semibold, design: .rounded))
                                .monospacedDigit()
                                .foregroundStyle(levelColor(item.level))
                        }
                    }
                }
            }

            if !subs.isEmpty {
                Divider().opacity(0.3)
                VStack(alignment: .leading, spacing: 5) {
                    Text(tr("订阅额度", "Subscriptions"))
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    ForEach(subs.prefix(3)) { item in
                        HStack {
                            Text(item.label.replacingOccurrences(of: " 订阅", with: "")).font(.system(size: 11.5))
                            Spacer()
                            Text(item.value)
                                .font(.system(size: 11.5, weight: .semibold))
                                .monospacedDigit()
                                .foregroundStyle(levelColor(item.level))
                        }
                    }
                }
            }

            if !tools.isEmpty {
                Divider().opacity(0.3)
                VStack(alignment: .leading, spacing: 4) {
                    Text(tr("工具用量", "Tools"))
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    ForEach(tools.prefix(3)) { tool in
                        HStack {
                            Text(tool.name).font(.system(size: 11.5))
                            Spacer()
                            Text("\(tool.costText) · \(tool.tokensText)")
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                    }
                }
            }
            Spacer(minLength: 0)
        }
        .padding(2)
    }
}

// MARK: - Widget Entrypoint

@main
struct StarmeterWidgetBundle: WidgetBundle {
    var body: some Widget {
        StarmeterDesktopWidget()
    }
}

struct StarmeterDesktopWidget: Widget {
    let kind: String = "StarmeterWidget"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: kind, intent: StarmeterWidgetConfigIntent.self, provider: StarmeterProvider()) { entry in
            StarmeterWidgetView(entry: entry)
        }
        .configurationDisplayName("Starmeter")
        .description("在 macOS 桌面和通知中心查看 API 剩余金额、订阅额度与今日 AI 用量。")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}
