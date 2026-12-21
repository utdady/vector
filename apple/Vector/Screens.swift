import SwiftUI

struct TodayScreen: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        TaskListScreen(
            title: "Today",
            subtitle: model.snapshot.today,
            sections: [
                ("Today", model.snapshot.todayTasks),
                ("Upcoming", model.snapshot.upcoming),
            ],
            defaultDueToday: true,
            empty: "Nothing due today. Add a task, or pull one in from Inbox."
        )
    }
}

struct InboxScreen: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        TaskListScreen(
            title: "Inbox",
            subtitle: "Triage undated tasks, then clear what is due.",
            sections: [
                ("To triage", model.snapshot.inboxTriage),
                ("Due today", model.snapshot.inboxDue),
            ],
            defaultDueToday: false,
            empty: "Inbox is clear."
        )
    }
}

struct TaskListScreen: View {
    @EnvironmentObject private var model: AppModel
    let title: String
    let subtitle: String
    let sections: [(String, [TaskRow])]
    let defaultDueToday: Bool
    let empty: String
    @State private var selected: TaskRow?

    var body: some View {
        List {
            Text(subtitle)
                .font(.subheadline)
                .foregroundStyle(Theme.muted)
                .listRowBackground(Theme.canvas)
            if sections.allSatisfy({ $0.1.isEmpty }) {
                Text(empty)
                    .foregroundStyle(Theme.muted)
                    .listRowBackground(Theme.canvas)
            }
            ForEach(sections, id: \.0) { section in
                if !section.1.isEmpty {
                    Section(section.0) {
                        ForEach(section.1) { task in
                            TaskRowView(task: task)
                                .contentShape(Rectangle())
                                .onTapGesture { selected = task }
                                .listRowBackground(Theme.elevated)
                        }
                    }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle(title)
        .safeAreaInset(edge: .bottom) {
            QuickAddBar(defaultDueToday: defaultDueToday)
        }
        .sheet(item: $selected) { task in
            TaskDetail(task: task)
        }
    }
}

struct TaskRowView: View {
    @EnvironmentObject private var model: AppModel
    let task: TaskRow

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Button {
                Task { await model.run(["op": "set_done", "id": task.id, "done": !task.done]) }
            } label: {
                Image(systemName: task.done ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(task.done ? Theme.accentText : Theme.muted)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(task.done ? "Mark open" : "Mark done")

            VStack(alignment: .leading, spacing: 4) {
                Text(task.title)
                    .foregroundStyle(task.done ? Theme.muted : Theme.text)
                    .strikethrough(task.done)
                HStack(spacing: 8) {
                    if task.overdue {
                        Text("Overdue").foregroundStyle(Theme.danger)
                    } else if let due = task.dueDate {
                        Text(due).foregroundStyle(Theme.teal)
                    }
                    if let time = task.dueTime { Text(time).foregroundStyle(Theme.text2) }
                    if let goal = task.goalTitle { Text(goal).foregroundStyle(Theme.accentText) }
                    if task.priority == "high" { Text("High").foregroundStyle(Theme.amber) }
                    if task.stepTotal > 0 {
                        Text("\(task.stepDone)/\(task.stepTotal)").foregroundStyle(Theme.muted)
                    }
                }
                .font(.caption)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 4)
    }
}

struct QuickAddBar: View {
    @EnvironmentObject private var model: AppModel
    let defaultDueToday: Bool

    var body: some View {
        HStack(spacing: 8) {
            TextField(defaultDueToday ? "Add to today" : "Add to inbox", text: $model.draft)
                .textFieldStyle(.plain)
                .foregroundStyle(Theme.text)
                .submitLabel(.done)
                .onSubmit { Task { await model.add(defaultDueToday: defaultDueToday) } }
            Button("Add") {
                Task { await model.add(defaultDueToday: defaultDueToday) }
            }
            .disabled(model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(Theme.elevated)
        .overlay(alignment: .top) { Divider().overlay(Theme.hairline) }
    }
}

struct TaskDetail: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let task: TaskRow

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Text(task.title).foregroundStyle(Theme.text)
                    if !task.notes.isEmpty {
                        Text(task.notes).foregroundStyle(Theme.text2)
                    }
                }
                Section("Schedule") {
                    Button("Due today") {
                        Task {
                            await model.run(["op": "set_due", "id": task.id, "due": model.snapshot.today])
                            dismiss()
                        }
                    }
                    Button("Clear due date") {
                        Task {
                            await model.run(["op": "set_due", "id": task.id, "due": NSNull()])
                            dismiss()
                        }
                    }
                }
                Section {
                    Button(task.done ? "Reopen" : "Mark done") {
                        Task {
                            await model.run(["op": "set_done", "id": task.id, "done": !task.done])
                            dismiss()
                        }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.canvas)
            .navigationTitle("Task")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

struct DashboardScreen: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        List {
            Section("Effort") {
                LabeledContent("This week", value: effortLabel)
                    .listRowBackground(Theme.elevated)
                LabeledContent("Open today", value: "\(openToday)")
                    .listRowBackground(Theme.elevated)
            }
            Section("Habits") {
                if model.snapshot.habits.isEmpty {
                    Text("No habits yet. They show up after a goal has habit check-ins.")
                        .foregroundStyle(Theme.muted)
                        .listRowBackground(Theme.canvas)
                }
                ForEach(model.snapshot.habits) { habit in
                    Button {
                        Task { await model.run(["op": "toggle_habit", "id": habit.id]) }
                    } label: {
                        HStack {
                            Image(systemName: habit.loggedToday ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(habit.loggedToday ? Theme.accentText : Theme.muted)
                            VStack(alignment: .leading) {
                                Text(habit.name).foregroundStyle(Theme.text)
                                Text("\(habit.goalTitle) · \(habit.weekCount)/\(habit.targetPerWeek) this week · streak \(habit.streak)")
                                    .font(.caption)
                                    .foregroundStyle(Theme.muted)
                            }
                        }
                    }
                    .listRowBackground(Theme.elevated)
                }
            }
            Section("Goals") {
                ForEach(model.snapshot.goals.filter { $0.status == "active" }) { goal in
                    HStack {
                        VStack(alignment: .leading) {
                            Text(goal.title).foregroundStyle(Theme.text)
                            Text(goal.category).font(.caption).foregroundStyle(Theme.muted)
                        }
                        Spacer()
                        Text("\(goal.openTasks) open").foregroundStyle(Theme.text2)
                    }
                    .listRowBackground(Theme.elevated)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Dashboard")
    }

    private var openToday: Int {
        model.snapshot.todayTasks.filter { !$0.done }.count
    }

    private var effortLabel: String {
        guard let weekly = model.snapshot.weeklyEffort else { return "No logs yet" }
        return "\(Int(weekly.rounded()))%"
    }
}

struct GoalsScreen: View {
    @EnvironmentObject private var model: AppModel
    @State private var title = ""
    @State private var area = ""

    var body: some View {
        List {
            Section("New goal") {
                TextField("Title", text: $title)
                TextField("Area", text: $area)
                Button("Add goal") {
                    Task {
                        await model.run(["op": "add_goal", "title": title, "area": area])
                        if model.error == nil {
                            title = ""
                            area = ""
                        }
                    }
                }
                .disabled(title.trimmingCharacters(in: .whitespaces).isEmpty || area.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .listRowBackground(Theme.elevated)

            Section("Goals") {
                if model.snapshot.goals.isEmpty {
                    Text("No goals yet.").foregroundStyle(Theme.muted).listRowBackground(Theme.canvas)
                }
                ForEach(model.snapshot.goals) { goal in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(goal.title).foregroundStyle(Theme.text)
                        Text("\(goal.category) · \(goal.openTasks) open · \(goal.status)")
                            .font(.caption)
                            .foregroundStyle(Theme.muted)
                        if let progress = goal.progress {
                            ProgressView(value: min(max(progress, 0), 1))
                                .tint(Theme.accent)
                        }
                    }
                    .listRowBackground(Theme.elevated)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Goals")
    }
}

struct MoreScreen: View {
    var body: some View {
        List {
            Section("Data") {
                Text("This device keeps its own Vector database. Nothing syncs.")
                    .foregroundStyle(Theme.text2)
                    .listRowBackground(Theme.elevated)
            }
            Section("Quick add") {
                Text("Same tokens as the desktop app: !high, #tag, @today, @friday, @5pm.")
                    .foregroundStyle(Theme.text2)
                    .listRowBackground(Theme.elevated)
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("More")
    }
}
