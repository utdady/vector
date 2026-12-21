import Foundation

struct Snapshot: Codable, Equatable {
    var today: String
    var todayTasks: [TaskRow]
    var inboxTriage: [TaskRow]
    var inboxDue: [TaskRow]
    var upcoming: [TaskRow]
    var goals: [GoalRow]
    var habits: [HabitRow]
    var effortPct: Int?
    var weeklyEffort: Double?
    var error: String?

    enum CodingKeys: String, CodingKey {
        case today
        case todayTasks = "today_tasks"
        case inboxTriage = "inbox_triage"
        case inboxDue = "inbox_due"
        case upcoming
        case goals
        case habits
        case effortPct = "effort_pct"
        case weeklyEffort = "weekly_effort"
        case error
    }

    static let empty = Snapshot(
        today: "",
        todayTasks: [],
        inboxTriage: [],
        inboxDue: [],
        upcoming: [],
        goals: [],
        habits: [],
        effortPct: nil,
        weeklyEffort: nil,
        error: nil
    )
}

struct TaskRow: Codable, Equatable, Identifiable, Hashable {
    var id: Int64
    var title: String
    var dueDate: String?
    var dueTime: String?
    var priority: String
    var tags: String
    var done: Bool
    var goalId: Int64?
    var goalTitle: String?
    var overdue: Bool
    var notes: String
    var stepDone: Int64
    var stepTotal: Int64

    enum CodingKeys: String, CodingKey {
        case id, title, priority, tags, done, overdue, notes
        case dueDate = "due_date"
        case dueTime = "due_time"
        case goalId = "goal_id"
        case goalTitle = "goal_title"
        case stepDone = "step_done"
        case stepTotal = "step_total"
    }
}

struct GoalRow: Codable, Equatable, Identifiable, Hashable {
    var id: Int64
    var title: String
    var category: String
    var status: String
    var progress: Double?
    var openTasks: Int

    enum CodingKeys: String, CodingKey {
        case id, title, category, status, progress
        case openTasks = "open_tasks"
    }
}

struct HabitRow: Codable, Equatable, Identifiable {
    var id: Int64
    var name: String
    var goalTitle: String
    var targetPerWeek: Int64
    var loggedToday: Bool
    var weekCount: Int64
    var streak: UInt32

    enum CodingKeys: String, CodingKey {
        case id, name, streak
        case goalTitle = "goal_title"
        case targetPerWeek = "target_per_week"
        case loggedToday = "logged_today"
        case weekCount = "week_count"
    }
}

struct CoreError: Codable {
    var error: String
}
