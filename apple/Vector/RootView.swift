import SwiftUI

enum Screen: String, CaseIterable, Identifiable, Hashable {
    case today, inbox, dashboard, goals, more

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: return "Today"
        case .inbox: return "Inbox"
        case .dashboard: return "Dashboard"
        case .goals: return "Goals"
        case .more: return "More"
        }
    }

    var symbol: String {
        switch self {
        case .today: return "sun.max"
        case .inbox: return "tray"
        case .dashboard: return "square.grid.2x2"
        case .goals: return "flag"
        case .more: return "ellipsis.circle"
        }
    }
}

struct RootView: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    @EnvironmentObject private var model: AppModel
    @State private var screen: Screen = .today

    var body: some View {
        Group {
            if sizeClass == .regular {
                regular
            } else {
                compact
            }
        }
        .background(Theme.canvas.ignoresSafeArea())
        .safeAreaInset(edge: .top, spacing: 0) {
            if let error = model.error {
                HStack(spacing: 12) {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(Theme.danger)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button("Dismiss") {
                        model.error = nil
                    }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(Theme.text)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Theme.elevated)
                .overlay(alignment: .bottom) { Divider().overlay(Theme.hairline) }
            }
        }
    }

    private var compact: some View {
        TabView(selection: $screen) {
            ForEach(Screen.allCases) { item in
                NavigationStack {
                    screenBody(item)
                }
                .tabItem { Label(item.title, systemImage: item.symbol) }
                .tag(item)
            }
        }
        .tint(Theme.accentText)
    }

    private var regular: some View {
        NavigationSplitView {
            List(Screen.allCases) { item in
                Button {
                    screen = item
                } label: {
                    Label(item.title, systemImage: item.symbol)
                        .foregroundStyle(screen == item ? Theme.accentText : Theme.text)
                }
            }
            .navigationTitle("Vector")
            .scrollContentBackground(.hidden)
            .background(Theme.canvas)
        } detail: {
            NavigationStack {
                screenBody(screen)
            }
        }
        .tint(Theme.accentText)
    }

    @ViewBuilder
    private func screenBody(_ screen: Screen) -> some View {
        switch screen {
        case .today: TodayScreen()
        case .inbox: InboxScreen()
        case .dashboard: DashboardScreen()
        case .goals: GoalsScreen()
        case .more: MoreScreen()
        }
    }
}
